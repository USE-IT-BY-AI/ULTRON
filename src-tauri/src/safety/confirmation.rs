use crate::safety::ptt::HidEventSource;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

fn detect_system_language_code() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
        {
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout);
                for line in raw.lines() {
                    let trimmed = line
                        .trim()
                        .trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')');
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

#[cfg(test)]
fn cached_locale_with_probe(
    slot: &std::sync::OnceLock<Option<String>>,
    probe: impl FnOnce() -> Option<String>,
) -> Option<&str> {
    slot.get_or_init(probe).as_deref()
}

pub(crate) fn active_system_language_code() -> Option<&'static str> {
    static CACHED_LOCALE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHED_LOCALE
        .get_or_init(detect_system_language_code)
        .as_deref()
}

pub(crate) fn keywords_for_locale(
    lang: &str,
) -> &'static [(CategoryLock, &'static [&'static str], &'static str)] {
    match lang.trim().to_ascii_lowercase().as_str() {
        "fr" => &[
            (CategoryLock::FileDeletion, &["supprimer", "effacer", "corbeille", "désinstaller"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["envoyer", "publier"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["payer", "acheter", "confirmer"], "sensitive GUI authorization or transaction action"),
        ],
        "de" => &[
            (CategoryLock::FileDeletion, &["löschen", "entfernen", "papierkorb", "deinstallieren"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["senden", "veröffentlichen"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["bezahlen", "kaufen", "bestätigen"], "sensitive GUI authorization or transaction action"),
        ],
        "es" => &[
            (CategoryLock::FileDeletion, &["eliminar", "borrar", "papelera", "desinstalar"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["enviar", "publicar"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["pagar", "comprar", "confirmar"], "sensitive GUI authorization or transaction action"),
        ],
        "it" => &[
            (CategoryLock::FileDeletion, &["elimina", "cancella", "cestino", "disinstalla"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["invia", "pubblica"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["paga", "acquista", "conferma"], "sensitive GUI authorization or transaction action"),
        ],
        "pt" => &[
            (CategoryLock::FileDeletion, &["apagar", "excluir", "lixeira", "desinstalar"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["enviar", "publicar"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["pagar", "comprar", "confirmar"], "sensitive GUI authorization or transaction action"),
        ],
        "nl" => &[
            (CategoryLock::FileDeletion, &["verwijderen", "wissen", "prullenbak", "deinstalleren"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["verzenden", "versturen", "publiceren"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["betalen", "kopen", "bevestigen"], "sensitive GUI authorization or transaction action"),
        ],
        "ru" => &[
            (CategoryLock::FileDeletion, &["удалить", "стереть", "корзин", "удаление"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["отправить", "опубликовать"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["оплатить", "купить", "подтвердить"], "sensitive GUI authorization or transaction action"),
        ],
        "uk" => &[
            (CategoryLock::FileDeletion, &["видалити", "стерти", "кошик"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["надіслати", "опублікувати"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["оплатити", "купити", "підтвердити"], "sensitive GUI authorization or transaction action"),
        ],
        "tr" => &[
            (CategoryLock::FileDeletion, &["sil", "çöp", "kaldır"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["gönder", "yayınla"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["öde", "satın al", "onayla"], "sensitive GUI authorization or transaction action"),
        ],
        "zh" | "zh-cn" | "zh-sg" | "zh-hans" | "zh-tw" | "zh-hk" | "zh-hant" => &[
            (
                CategoryLock::FileDeletion,
                &["删除", "移除", "废纸篓", "卸载", "刪除", "垃圾桶", "清除"],
                "destructive deletion/removal action",
            ),
            (
                CategoryLock::MessagingAndEmail,
                &["发送", "发布", "提交", "傳送", "發送", "發布", "回覆", "撥打"],
                "externally visible message/submission action",
            ),
            (
                CategoryLock::SystemAndSecurity,
                &["關機", "重新啟動"],
                "system or security state-altering action",
            ),
            (
                CategoryLock::ComputerUseSensitive,
                &["付款", "支付", "购买", "确认", "購買", "確認", "授權", "轉帳"],
                "sensitive GUI authorization or transaction action",
            ),
        ],
        "ja" => &[
            (CategoryLock::FileDeletion, &["削除", "消去", "ゴミ箱", "アンインストール"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["送信", "投稿", "公開"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["支払", "購入", "確定", "承認"], "sensitive GUI authorization or transaction action"),
        ],
        "ko" => &[
            (CategoryLock::FileDeletion, &["삭제", "지우기", "휴지통", "제거"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["보내기", "전송", "게시"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["결제", "구매", "확인", "승인"], "sensitive GUI authorization or transaction action"),
        ],
        "hi" => &[
            (CategoryLock::FileDeletion, &["हटाएं", "मिटाएं", "डिलीट", "कचरा"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["भेजें", "प्रकाशित"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["भुगतान", "खरीदें", "पुष्टि"], "sensitive GUI authorization or transaction action"),
        ],
        "id" => &[
            (CategoryLock::FileDeletion, &["hapus", "buang", "sampah", "copot"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["kirim", "terbitkan"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["bayar", "beli", "konfirmasi"], "sensitive GUI authorization or transaction action"),
        ],
        "vi" => &[
            (CategoryLock::FileDeletion, &["xóa", "xoá", "thùng rác", "gỡ cài đặt"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["gửi", "đăng"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["thanh toán", "mua", "xác nhận"], "sensitive GUI authorization or transaction action"),
        ],
        "th" => &[
            (CategoryLock::FileDeletion, &["ลบ", "ถังขยะ", "ถอนการติดตั้ง"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["ส่ง", "เผยแพร่"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["ชำระเงิน", "จ่าย", "ซื้อ", "ยืนยัน"], "sensitive GUI authorization or transaction action"),
        ],
        "pl" => &[
            (CategoryLock::FileDeletion, &["usuń", "wymaż", "kosz", "odinstaluj"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["wyślij", "opublikuj"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["zapłać", "kup", "potwierdź"], "sensitive GUI authorization or transaction action"),
        ],
        "sv" => &[
            (CategoryLock::FileDeletion, &["radera", "ta bort", "papperskorg", "avinstallera"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["skicka", "publicera"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["betala", "köp", "bekräfta"], "sensitive GUI authorization or transaction action"),
        ],
        "da" => &[
            (CategoryLock::FileDeletion, &["slet", "fjern", "papirkurv", "afinstaller"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["send", "offentliggør"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["betal", "køb", "bekræft"], "sensitive GUI authorization or transaction action"),
        ],
        "nb" | "no" | "nn" => &[
            (CategoryLock::FileDeletion, &["slett", "fjern", "papirkurv", "avinstaller"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["send", "publiser"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["betal", "kjøp", "bekreft"], "sensitive GUI authorization or transaction action"),
        ],
        "fi" => &[
            (CategoryLock::FileDeletion, &["poista", "roskakori", "poista asennus"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["lähetä", "julkaise"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["maksa", "osta", "vahvista"], "sensitive GUI authorization or transaction action"),
        ],
        "el" => &[
            (CategoryLock::FileDeletion, &["διαγραφή", "κάδος", "απεγκατάσταση"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["αποστολή", "δημοσίευση"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["πληρωμή", "αγορά", "επιβεβαίωση"], "sensitive GUI authorization or transaction action"),
        ],
        "cs" => &[
            (CategoryLock::FileDeletion, &["smazat", "odstranit", "koš", "odinstalovat"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["odeslat", "zveřejnit"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["zaplatit", "koupit", "potvrdit"], "sensitive GUI authorization or transaction action"),
        ],
        "hu" => &[
            (CategoryLock::FileDeletion, &["törlés", "törlése", "kuka", "eltávolítás"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["küldés", "küldése", "közzététel"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["fizetés", "vásárlás", "megerősítés"], "sensitive GUI authorization or transaction action"),
        ],
        "ro" => &[
            (CategoryLock::FileDeletion, &["șterge", "sterge", "coș", "dezinstalează"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["trimite", "publică"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["plătește", "cumpără", "confirmă"], "sensitive GUI authorization or transaction action"),
        ],
        "he" | "iw" => &[
            (CategoryLock::FileDeletion, &["מחק", "הסר", "אשפה"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["שלח", "פרסם"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["שלם", "קנה", "אשר"], "sensitive GUI authorization or transaction action"),
        ],
        _ => &[],
    }
}

fn contains_keyword(haystack: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|kw| haystack.contains(kw))
}

pub(crate) fn classify_keywords_for_locale(
    lowered_label: &str,
    locale: Option<&str>,
) -> Option<(CategoryLock, &'static str)> {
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
    let extra = locale.map(keywords_for_locale).unwrap_or(&[]);
    for (category, keywords, reason) in RULES.iter().chain(extra.iter()) {
        if contains_keyword(lowered_label, keywords) {
            return Some((*category, *reason));
        }
    }
    None
}

fn classify_keywords(lowered_label: &str) -> Option<(CategoryLock, &'static str)> {
    classify_keywords_for_locale(lowered_label, active_system_language_code())
}

fn classify_sensitive_menu_text(lowered: &str) -> Option<(CategoryLock, &'static str)> {
    if let Some(hit) = classify_keywords(lowered) {
        return Some(hit);
    }
    const EXTRA_MENU_TERMS: &[&str] = &[
        "eject",
        "unmount",
        "log out",
        "logout",
        "sign out",
        "clear history",
        "revoke",
        "overwrite",
        "disconnect",
        "force quit",
    ];
    if EXTRA_MENU_TERMS.iter().any(|term| lowered.contains(term)) {
        return Some((
            CategoryLock::SystemAndSecurity,
            "sensitive system or session menu action",
        ));
    }
    None
}

fn sensitive_menu_op_for_category(category: CategoryLock) -> &'static str {
    match category {
        CategoryLock::FileDeletion => "click_sensitive_menu_item_files",
        CategoryLock::MessagingAndEmail => "click_sensitive_menu_item_msg",
        CategoryLock::ComputerUseSensitive => "click_sensitive_menu_item_ui",
        CategoryLock::SystemAndSecurity => "click_sensitive_menu_item_security",
    }
}

fn category_for_sensitive_menu_op(op: &str) -> Option<CategoryLock> {
    match op {
        "click_sensitive_menu_item_files" => Some(CategoryLock::FileDeletion),
        "click_sensitive_menu_item_msg" => Some(CategoryLock::MessagingAndEmail),
        "click_sensitive_menu_item_ui" => Some(CategoryLock::ComputerUseSensitive),
        "click_sensitive_menu_item_security" => Some(CategoryLock::SystemAndSecurity),
        _ => None,
    }
}

fn is_safe_message_op(op_lower: &str) -> bool {
    matches!(
        op_lower,
        "search"
            | "search_contacts"
            | "get_contact"
            | "list"
            | "read"
            | "draft"
            | "draft_email"
            | "lookup"
            | "check"
            | "list_unread_emails"
            | "search_emails"
            | "open_chat"
            | "open_mailto"
            | "flag_email"
            | "mark_read"
            | "archive_email"
            | "move_email"
    )
}

pub fn is_safe_computer_use_op(op: &str) -> bool {
    matches!(
        op,
        "get_ax_tree" | "capture_screen" | "scroll" | "wait" | "confirm_step_limit"
    )
}

fn is_return_key(key: &str) -> bool {
    matches!(
        key.trim().to_lowercase().as_str(),
        "return" | "enter" | "kp_enter" | "\r" | "\n"
    )
}

fn has_non_empty_list_or_str(args: &serde_json::Value, keys: &[&str]) -> bool {
    keys.iter().any(|key| match args.get(*key) {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .any(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
        Some(serde_json::Value::String(s)) => !s.trim().is_empty(),
        _ => false,
    })
}

fn is_status_query_value(args: &serde_json::Value) -> bool {
    if args.get("enabled").is_some_and(|v| v.is_boolean())
        || args.get("value").is_some_and(|v| v.is_boolean())
    {
        return false;
    }
    let is_status = |val: Option<&str>| {
        matches!(
            val.map(str::trim).map(str::to_lowercase).as_deref(),
            Some("status" | "list" | "get" | "check" | "read" | "info" | "state" | "query")
        )
    };
    if let Some(val) = args.get("value").filter(|v| !v.is_null()) {
        return is_status(val.as_str());
    }
    is_status(args.get("operation").and_then(|v| v.as_str()))
        || is_status(args.get("action").and_then(|v| v.as_str()))
}

fn has_mutation_value_or_enabled(args: &serde_json::Value) -> bool {
    if args.get("enabled").is_some_and(|v| v.is_boolean())
        || args.get("value").is_some_and(|v| v.is_boolean())
        || args.get("value").is_some_and(|v| v.is_number())
    {
        return true;
    }
    args.get("value")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

/// Single Rust source of truth for normalizing Tier 1-2 operation names and
/// escalating flag-driven Sensitive behavior (force quit, overwrite, in-place
/// conversions, synthetic keystrokes, Empty Trash, external calendar invites,
/// mutating system/network toggles) so Python/LLM hints can never downgrade risk.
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
            } else if op_lower == "click_menu_bar_item" {
                let menu_text = arguments
                    .and_then(|v| v.get("menu_path"))
                    .map(|val| match val {
                        serde_json::Value::Array(items) => items
                            .iter()
                            .filter_map(|i| i.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                        serde_json::Value::String(s) => s.clone(),
                        _ => String::new(),
                    })
                    .unwrap_or_default()
                    .to_lowercase();
                if let Some((category, _)) = classify_sensitive_menu_text(&menu_text) {
                    effective_op = Some(sensitive_menu_op_for_category(category).to_string());
                }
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
        "set_system_setting" => {
            let setting = arguments
                .and_then(|v| v.get("setting"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            if let Some(ref s) = setting {
                // `setting` is the primary selector for `set_system_setting`;
                // prevent an extra `operation` arg from shadowing e.g. `restart`.
                effective_op = Some(s.clone());
            }
            let op_lower = effective_op
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            let key = setting.as_deref().unwrap_or(op_lower.as_str());
            if let Some(args) = arguments {
                match key {
                    "low_power_mode" | "get_low_power_mode" | "set_low_power_mode" => {
                        if has_mutation_value_or_enabled(args) && !is_status_query_value(args) {
                            effective_op = Some("set_low_power_mode".to_string());
                        } else {
                            effective_op = Some("get_low_power_mode".to_string());
                        }
                    }
                    "wifi" | "wi-fi" => {
                        if is_status_query_value(args) {
                            effective_op = Some("wifi_status".to_string());
                        } else if has_non_empty_list_or_str(args, &["ssid"]) {
                            effective_op = Some("connect_wifi".to_string());
                        } else {
                            effective_op = Some("toggle_wifi".to_string());
                        }
                    }
                    "bluetooth" => {
                        if is_status_query_value(args) {
                            effective_op = Some("bluetooth_status".to_string());
                        } else {
                            effective_op = Some("toggle_bluetooth".to_string());
                        }
                    }
                    "vpn" => {
                        if is_status_query_value(args) {
                            effective_op = Some("list_vpn".to_string());
                        } else if args
                            .get("value")
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| s.eq_ignore_ascii_case("disconnect"))
                        {
                            effective_op = Some("vpn_disconnect".to_string());
                        } else {
                            effective_op = Some("vpn_connect".to_string());
                        }
                    }
                    "airdrop" => {
                        effective_op = Some("set_airdrop".to_string());
                    }
                    _ => {}
                }
            }
        }
        "calendar_and_reminders" => {
            let op_lower = effective_op
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            if matches!(op_lower.as_str(), "create" | "create_event" | "add_event")
                && arguments.is_some_and(|args| {
                    has_non_empty_list_or_str(args, &["attendees", "invitees"])
                })
            {
                effective_op = Some("create_event_with_invites".to_string());
            }
        }
        "open_url" => {
            let op_lower = effective_op
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            let js_code = arguments
                .and_then(|args| args.get("js_code").or_else(|| args.get("script")))
                .and_then(|v| v.as_str());
            let is_js_op = js_code.is_some_and(|s| !s.trim().is_empty())
                || matches!(
                    op_lower.as_str(),
                    "run_javascript"
                        | "run_safe_javascript"
                        | "execute_javascript"
                        | "run_js"
                        | "javascript"
                        | "js"
                );
            if is_js_op {
                let safe = js_code.is_some_and(crate::os_tools::browser::is_safe_browser_js);
                effective_op = Some(if safe {
                    "run_safe_javascript".to_string()
                } else {
                    "run_javascript".to_string()
                });
            }
        }
        "media_control" => {
            let primary = arguments
                .and_then(|v| v.get("operation"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            let legacy = arguments
                .and_then(|v| v.get("action"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            // Fail closed: if legacy `action` specifies a recording/voice-memo operation,
            // never let another arg downgrade it; otherwise prefer canonical `operation`.
            if legacy.as_deref().is_some_and(|a| {
                (a.contains("record") && a != "stop_recording") || a.contains("voice_memo")
            }) {
                effective_op = legacy;
            } else if primary.is_some() {
                effective_op = primary;
            } else if legacy.is_some() {
                effective_op = legacy;
            }
        }
        "send_message" => {
            let op_lower = effective_op
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            if op_lower.is_empty() || op_lower == "send" {
                if let Some(channel) = arguments
                    .and_then(|v| v.get("channel"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_lowercase)
                {
                    let mapped = match channel.as_str() {
                        "facetime" | "facetime_audio" | "facetime_video" | "facetime-audio" => {
                            "facetime_call"
                        }
                        "phone" | "tel" | "call" => "phone_call",
                        "email" | "mail" | "mailto" => "send_email",
                        _ => "send",
                    };
                    effective_op = Some(mapped.to_string());
                } else if op_lower.is_empty()
                    && arguments.is_some_and(|args| has_non_empty_list_or_str(args, &["recipient"]))
                {
                    effective_op = Some("send".to_string());
                }
            }
            if op_lower == "move_email"
                && arguments.is_some_and(|args| {
                    ["destination_mailbox", "mailbox"].iter().any(|key| {
                        args.get(*key)
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .is_some_and(crate::os_tools::communication::is_trash_mailbox_name)
                    })
                })
            {
                effective_op = Some("move_email_sensitive".to_string());
            }
        }
        "manage_contacts" => {
            if let Some(op) = effective_op.as_deref() {
                if op.eq_ignore_ascii_case("create") {
                    effective_op = Some("create_contact".to_string());
                } else if op.eq_ignore_ascii_case("update") {
                    effective_op = Some("update_contact".to_string());
                }
            }
        }
        _ => {}
    }

    effective_op
}

fn custom_keyword_haystack(
    target: &SensitiveActionTarget,
    action_label: &str,
    extra_context: Option<&str>,
) -> String {
    let mut parts = vec![action_label.to_lowercase()];
    if let Some(extra) = extra_context {
        let trimmed = extra.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_lowercase());
        }
    }
    match target {
        SensitiveActionTarget::Tool {
            name,
            operation,
            target_summary,
        } => {
            parts.push(name.to_lowercase());
            if let Some(op) = operation {
                parts.push(op.to_lowercase());
            }
            parts.push(target_summary.to_lowercase());
        }
        SensitiveActionTarget::ComputerUseClick {
            element_label,
            element_role,
        } => {
            parts.push(element_label.to_lowercase());
            parts.push(element_role.to_lowercase());
        }
        SensitiveActionTarget::ComputerUseKeystroke { key, .. } => {
            parts.push(key.to_lowercase());
        }
        SensitiveActionTarget::ComputerUseTypeText { text } => {
            parts.push(text.to_lowercase());
        }
    }
    parts.join(" ")
}

pub struct CustomKeywordFilter<'a> {
    pub keywords: &'a [String],
    pub extra_context: Option<&'a str>,
}

/// Deterministic risk classification including Owner-configured custom sensitive keywords.
pub fn classify_action_risk_with_custom_keywords(
    target: &SensitiveActionTarget,
    action_label: &str,
    extra_context: Option<&str>,
    custom_keywords: &[String],
) -> ActionRisk {
    let base = classify_action_risk(target);
    if !matches!(base, ActionRisk::Safe) || custom_keywords.is_empty() {
        return base;
    }
    let haystack = custom_keyword_haystack(target, action_label, extra_context);
    for raw_kw in custom_keywords {
        let kw = raw_kw.trim().to_lowercase();
        if !kw.is_empty() && haystack.contains(&kw) {
            return ActionRisk::Sensitive {
                category: CategoryLock::ComputerUseSensitive,
                reason: format!("matched custom sensitive keyword '{kw}'"),
            };
        }
    }
    ActionRisk::Safe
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
                "open_application"
                | "search_files"
                | "list_shortcuts"
                | "show_native_prompt"
                | "lookup_definition"
                | "open_maps"
                | "open_weather"
                | "open_find_my"
                | "open_podcasts"
                | "open_book"
                | "play_audiobook"
                | "play_podcast" => ActionRisk::Safe,
                "open_url" => {
                    if matches!(
                        op.as_str(),
                        "" | "open"
                            | "open_url"
                            | "web_search"
                            | "search"
                            | "get_active_tab"
                            | "active_tab"
                            | "extract_page_text"
                            | "get_page_text"
                            | "read_page"
                            | "add_to_reading_list"
                            | "reading_list"
                            | "run_safe_javascript"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!(
                                "executing browser JavaScript or unclassified browser operation '{op}' ({target_summary})"
                            ),
                        }
                    }
                }
                "run_shortcut" => ActionRisk::Sensitive {
                    category: CategoryLock::SystemAndSecurity,
                    reason: format!("running macOS Shortcut '{target_summary}'"),
                },
                "run_terminal_command" => ActionRisk::Sensitive {
                    category: CategoryLock::SystemAndSecurity,
                    reason: format!("executing Terminal command '{target_summary}'"),
                },
                "connect_screen_sharing" => ActionRisk::Sensitive {
                    category: CategoryLock::SystemAndSecurity,
                    reason: format!("connecting Screen Sharing (VNC) to '{target_summary}'"),
                },
                "control_home" => ActionRisk::Sensitive {
                    category: CategoryLock::SystemAndSecurity,
                    reason: format!("controlling HomeKit accessory or scene '{target_summary}'"),
                },
                "manage_photos" => {
                    if matches!(
                        op.as_str(),
                        "search" | "search_photos" | "slideshow" | "start_slideshow"
                    ) {
                        ActionRisk::Safe
                    } else if matches!(
                        op.as_str(),
                        "delete" | "delete_photos" | "delete_album" | "delete_folder"
                    ) {
                        ActionRisk::Sensitive {
                            category: CategoryLock::FileDeletion,
                            reason: format!(
                                "deleting Photos album/folder via '{op}' ({target_summary})"
                            ),
                        }
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!(
                                "exporting or modifying Photos media via '{op}' ({target_summary})"
                            ),
                        }
                    }
                }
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
                                | "three_up"
                                | "tile_three_up"
                                | "corners"
                                | "tile_corners"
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
                    } else if op == "click_menu_bar_item" {
                        if let Some((category, reason)) =
                            classify_sensitive_menu_text(&target_summary.to_lowercase())
                        {
                            ActionRisk::Sensitive {
                                category,
                                reason: format!(
                                    "{reason} in menu bar item ({target_summary})"
                                ),
                            }
                        } else {
                            ActionRisk::Safe
                        }
                    } else if let Some(category) = category_for_sensitive_menu_op(&op) {
                        ActionRisk::Sensitive {
                            category,
                            reason: format!(
                                "sensitive menu bar item ({target_summary})"
                            ),
                        }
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
                            | "get_finder_selection"
                            | "list_disks"
                            | "create_folder"
                            | "copy"
                            | "compress"
                            | "convert_image"
                            | "convert_document"
                    ) {
                        ActionRisk::Safe
                    } else if matches!(op.as_str(), "mount_disk" | "eject_disk") {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!("mounting/ejecting disk via '{op}' ({target_summary})"),
                        }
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
                    if !op.is_empty() && is_safe_message_op(&op) {
                        ActionRisk::Safe
                    } else if matches!(
                        op.as_str(),
                        "delete_email"
                            | "delete_contact"
                            | "delete"
                            | "remove"
                            | "move_email_sensitive"
                    ) {
                        let reason = if op == "move_email_sensitive" {
                            format!("moving email to trash/junk/spam mailbox ({target_summary})")
                        } else {
                            format!("deleting communication item ({op}: {target_summary})")
                        };
                        ActionRisk::Sensitive {
                            category: CategoryLock::FileDeletion,
                            reason,
                        }
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::MessagingAndEmail,
                            reason: format!("sending communication or placing call ({target_summary})"),
                        }
                    }
                }
                "manage_contacts" => {
                    if matches!(
                        op.as_str(),
                        "search"
                            | "search_contacts"
                            | "get"
                            | "get_contact"
                            | "list"
                            | "create"
                            | "create_contact"
                            | "update"
                            | "update_contact"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::FileDeletion,
                            reason: format!("modifying/deleting contacts via '{op}' ({target_summary})"),
                        }
                    }
                }
                "set_system_setting" => {
                    if matches!(
                        op.as_str(),
                        "lock_screen"
                            | "lock"
                            | "display_sleep"
                            | "sleep_display"
                            | "caffeinate"
                            | "caffeinate_start"
                            | "caffeinate_stop"
                            | "battery"
                            | "battery_status"
                            | "get_low_power_mode"
                            | "dark_mode"
                            | "brightness"
                            | "night_shift"
                            | "true_tone"
                            | "wallpaper"
                            | "dock"
                            | "screen_saver"
                            | "stop_screen_saver"
                            | "focus"
                            | "dnd"
                            | "do_not_disturb"
                            | "open_settings_pane"
                            | "system_info"
                            | "check_updates"
                            | "check_software_updates"
                            | "time_machine_status"
                            | "stop_backup"
                            | "wifi_status"
                            | "bluetooth_status"
                            | "list_vpn"
                            | "ip_info"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!(
                                "changing power, network, or security setting ({op}: {target_summary})"
                            ),
                        }
                    }
                }
                "manage_network" => {
                    if matches!(
                        op.as_str(),
                        "wifi_status"
                            | "list_wifi"
                            | "bluetooth_status"
                            | "list_vpn"
                            | "ip_info"
                            | "list_network_services"
                            | "speed_test"
                            | "get_dns"
                            | "get_proxy"
                            | "get_location"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!("modifying network/radio state via '{op}' ({target_summary})"),
                        }
                    }
                }
                "media_control" => {
                    if matches!(
                        op.as_str(),
                        "volume_set"
                            | "volume_up"
                            | "volume_down"
                            | "set_volume"
                            | "get_volume"
                            | "mute"
                            | "unmute"
                            | "toggle_mute"
                            | "mic_volume"
                            | "set_mic_volume"
                            | "list_audio_devices"
                            | "switch_audio_device"
                            | "play_pause"
                            | "play"
                            | "pause"
                            | "next"
                            | "next_track"
                            | "previous"
                            | "previous_track"
                            | "now_playing"
                            | "music"
                            | "spotify"
                            | "apple_tv"
                            | "tv"
                            | "say"
                            | "speak"
                            | "play_sound"
                            | "screenshot"
                            | "stop_recording"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!(
                                "starting capture/recording or unclassified media action '{op}' ({target_summary})"
                            ),
                        }
                    }
                }
                "calendar_and_reminders" => {
                    if matches!(
                        op.as_str(),
                        "list"
                            | "query"
                            | "search"
                            | "get"
                            | "read"
                            | "show"
                            | "check"
                            | "list_calendars"
                            | "list_events"
                            | "create"
                            | "create_event"
                            | "add_event"
                            | "list_reminders"
                            | "create_reminder"
                            | "complete_reminder"
                            | "open_calendar_view"
                            | "list_notes"
                            | "search_notes"
                            | "get_note"
                            | "read_note"
                            | "create_note"
                            | "append_note"
                            | "set_timer"
                            | "start_timer"
                            | "pause_timer"
                            | "resume_timer"
                            | "cancel_timer"
                            | "cancel_timers"
                            | "stop_timer"
                            | "create_alarm"
                            | "add_alarm"
                            | "set_alarm"
                            | "update_alarm"
                            | "toggle_alarm"
                            | "snooze_alarm"
                            | "dismiss_alarm"
                            | "start_stopwatch"
                            | "stop_stopwatch"
                            | "lap_stopwatch"
                            | "reset_stopwatch"
                    ) {
                        ActionRisk::Safe
                    } else if matches!(op.as_str(), "create_event_with_invites" | "send_invite") {
                        ActionRisk::Sensitive {
                            category: CategoryLock::MessagingAndEmail,
                            reason: format!("sending external calendar invites ({target_summary})"),
                        }
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::FileDeletion,
                            reason: format!(
                                "deleting or mutating calendar/reminder/note item via '{op}' ({target_summary})"
                            ),
                        }
                    }
                }
                "computer_use" => {
                    if is_safe_computer_use_op(&op) {
                        return ActionRisk::Safe;
                    }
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
    let normalized_tokens: Vec<String> = transcript
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            let normalized = if c == '’' { '\'' } else { c };
            if normalized.is_alphanumeric() || normalized == '\'' {
                normalized
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if normalized_tokens.is_empty() {
        return SpokenConfirmationIntent::Ambiguous;
    }
    let padded = format!(" {} ", normalized_tokens.join(" "));
    let contains_term = |term: &str| padded.contains(&format!(" {term} "));

    let reject_terms = [
        "no",
        "not",
        "never",
        "cancel",
        "stop",
        "abort",
        "reject",
        "deny",
        "don't",
        "dont",
        "do not",
        "never mind",
        "لا",
        "مش",
        "إلغاء",
        "الغاء",
        "الغي",
        "قف",
        "توقف",
        "رفض",
        "ارفض",
    ];
    if reject_terms.iter().any(|t| contains_term(t)) {
        return SpokenConfirmationIntent::Reject;
    }
    let confirm_terms = [
        "yes",
        "confirm",
        "approve",
        "proceed",
        "go ahead",
        "ok",
        "okay",
        "do it",
        "just do it",
        "نعم",
        "تأكيد",
        "تاكيد",
        "موافق",
        "نفذ",
        "أيوه",
        "ايوه",
        "اه",
    ];
    if confirm_terms.iter().any(|t| contains_term(t)) {
        return SpokenConfirmationIntent::Confirm;
    }
    SpokenConfirmationIntent::Ambiguous
}

/// Extends spoken confirmation phrases strictly for Step Limit pause/resume prompts so
/// words like "continue" or "أكمل" never accidentally approve destructive Confirmation Gates.
pub fn classify_spoken_step_limit_intent(transcript: &str) -> SpokenConfirmationIntent {
    match classify_spoken_confirmation_intent(transcript) {
        SpokenConfirmationIntent::Ambiguous => {
            let lowered = format!(" {} ", transcript.trim().to_lowercase());
            let step_limit_terms = [
                "continue",
                "keep going",
                "resume",
                "أكمل",
                "اكمل",
                "كمل",
                "استمر",
                "متابعة",
            ];
            if step_limit_terms
                .iter()
                .any(|t| lowered.contains(&format!(" {t} ")) || transcript.trim().eq_ignore_ascii_case(t))
            {
                SpokenConfirmationIntent::Confirm
            } else {
                SpokenConfirmationIntent::Ambiguous
            }
        }
        other => other,
    }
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
    fn arm_cancellable_auth(&self) {}
    fn cancel_active(&self) {}
}

#[cfg(target_os = "macos")]
struct ActiveLaContext(objc2::rc::Retained<objc2_local_authentication::LAContext>);

#[cfg(target_os = "macos")]
// Apple documents -[LAContext invalidate] as safe to invoke from another thread to cancel evaluation.
unsafe impl Send for ActiveLaContext {}

type AuthWaitState = Arc<(Mutex<Option<Result<(), DeviceAuthError>>>, Condvar)>;

struct ActiveLaWait {
    wait_state: AuthWaitState,
    #[cfg(target_os = "macos")]
    context: ActiveLaContext,
}

#[derive(Default)]
struct LocalAuthState {
    cancelled: bool,
    active: Option<ActiveLaWait>,
}

#[derive(Default)]
pub struct LocalAuthenticationAuthenticator {
    state: Mutex<LocalAuthState>,
}

impl LocalAuthenticationAuthenticator {
    #[cfg(target_os = "macos")]
    pub fn policy() -> objc2_local_authentication::LAPolicy {
        objc2_local_authentication::LAPolicy::DeviceOwnerAuthentication
    }
}

impl DeviceAuthenticator for LocalAuthenticationAuthenticator {
    fn arm_cancellable_auth(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.cancelled = false;
        }
    }

    fn cancel_active(&self) {
        let active = if let Ok(mut guard) = self.state.lock() {
            guard.cancelled = true;
            guard.active.take()
        } else {
            None
        };
        if let Some(active) = active {
            #[cfg(target_os = "macos")]
            unsafe {
                active.context.0.invalidate();
            }
            if let Ok(mut outcome_guard) = active.wait_state.0.lock() {
                if outcome_guard.is_none() {
                    *outcome_guard = Some(Err(DeviceAuthError::Cancelled));
                    active.wait_state.1.notify_all();
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn authenticate_owner(&self, reason: &str) -> Result<(), DeviceAuthError> {
        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSError, NSString};
        use objc2_local_authentication::{LAContext, LAError};

        {
            let mut active_guard = self
                .state
                .lock()
                .map_err(|_| DeviceAuthError::Failed("auth state mutex poisoned".to_string()))?;
            if active_guard.cancelled {
                active_guard.cancelled = false;
                return Err(DeviceAuthError::Cancelled);
            }
        }

        let context = unsafe { LAContext::new() };
        let policy = Self::policy();
        unsafe {
            context
                .canEvaluatePolicy_error(policy)
                .map_err(|err| DeviceAuthError::Unavailable(err.localizedDescription().to_string()))?;
        }

        let state = Arc::new((Mutex::new(None::<Result<(), DeviceAuthError>>), Condvar::new()));
        {
            let mut active_guard = self
                .state
                .lock()
                .map_err(|_| DeviceAuthError::Failed("auth state mutex poisoned".to_string()))?;
            if active_guard.cancelled {
                active_guard.cancelled = false;
                return Err(DeviceAuthError::Cancelled);
            }
            active_guard.active = Some(ActiveLaWait {
                wait_state: state.clone(),
                context: ActiveLaContext(context.clone()),
            });
        }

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
                if guard.is_none() {
                    *guard = Some(outcome);
                    cb_state.1.notify_all();
                }
            }
        });

        let ns_reason = NSString::from_str(reason);
        unsafe {
            context.evaluatePolicy_localizedReason_reply(policy, &ns_reason, &reply);
        }

        let result = (|| {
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
        })();

        if let Ok(mut active_guard) = self.state.lock() {
            active_guard.active = None;
            active_guard.cancelled = false;
        }
        result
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ConfirmationPromptMeta {
    prompt_kind: Option<String>,
    confirm_label: Option<String>,
    cancel_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingConfirmation {
    pub action_id: String,
    pub action_label: String,
    pub category: CategoryLock,
    pub reason: String,
    pub touch_id_required: bool,
    pub timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_hotkey: Option<String>,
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
    deadline: Instant,
    resolution: Option<PendingResolution>,
}

pub struct ConfirmationGateEngine {
    timeout: Duration,
    authenticator: Arc<dyn DeviceAuthenticator>,
    pending: Mutex<Option<PendingWaitSlot>>,
    cv: Condvar,
    next_id: AtomicU64,
    touch_id_cancelled: AtomicBool,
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
            touch_id_cancelled: AtomicBool::new(false),
        }
    }

    pub fn active_pending(&self) -> Option<PendingConfirmation> {
        self.pending
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|slot| slot.info.clone()))
    }

    pub fn active_pending_with_remaining(&self) -> Option<(PendingConfirmation, Duration)> {
        self.pending.lock().ok().and_then(|g| {
            g.as_ref().and_then(|slot| {
                if slot.resolution.is_some() {
                    return None;
                }
                let remaining = slot.deadline.checked_duration_since(Instant::now())?;
                if remaining.is_zero() {
                    None
                } else {
                    Some((slot.info.clone(), remaining))
                }
            })
        })
    }

    pub fn evaluate_and_wait(
        &self,
        target: &SensitiveActionTarget,
        action_label: &str,
        locks: &CategoryLocks,
        touch_id_enabled: bool,
        on_pending: impl FnOnce(&PendingConfirmation),
    ) -> GateOutcome {
        self.evaluate_and_wait_with_custom_keywords(
            target,
            action_label,
            locks,
            touch_id_enabled,
            CustomKeywordFilter {
                keywords: &[],
                extra_context: None,
            },
            on_pending,
        )
    }

    pub fn evaluate_and_wait_with_custom_keywords(
        &self,
        target: &SensitiveActionTarget,
        action_label: &str,
        locks: &CategoryLocks,
        touch_id_enabled: bool,
        filter: CustomKeywordFilter<'_>,
        on_pending: impl FnOnce(&PendingConfirmation),
    ) -> GateOutcome {
        let (category, reason) = match classify_action_risk_with_custom_keywords(
            target,
            action_label,
            filter.extra_context,
            filter.keywords,
        ) {
            ActionRisk::Safe => return GateOutcome::SafeAllowed,
            ActionRisk::Sensitive { category, reason } => (category, reason),
        };

        if locks.is_locked(category) {
            return GateOutcome::CategoryLocked {
                category,
                reason: format!("{} is disabled by Category Lock", category.label()),
            };
        }

        self.wait_for_owner_decision(
            category,
            reason,
            action_label,
            touch_id_enabled,
            ConfirmationPromptMeta::default(),
            on_pending,
        )
    }

    pub fn await_step_limit_decision(
        &self,
        action_label: &str,
        reason: &str,
        additional_steps: u32,
        ar: bool,
        on_pending: impl FnOnce(&PendingConfirmation),
    ) -> GateOutcome {
        let confirm_label = if ar {
            format!("متابعة (+{additional_steps})")
        } else {
            format!("Continue (+{additional_steps})")
        };
        let cancel_label = if ar {
            "إيقاف".to_string()
        } else {
            "Stop".to_string()
        };
        self.wait_for_owner_decision(
            CategoryLock::ComputerUseSensitive,
            reason.to_string(),
            action_label,
            false,
            ConfirmationPromptMeta {
                prompt_kind: Some("step_limit".to_string()),
                confirm_label: Some(confirm_label),
                cancel_label: Some(cancel_label),
            },
            on_pending,
        )
    }

    fn wait_for_owner_decision(
        &self,
        category: CategoryLock,
        reason: String,
        action_label: &str,
        touch_id_enabled: bool,
        meta: ConfirmationPromptMeta,
        on_pending: impl FnOnce(&PendingConfirmation),
    ) -> GateOutcome {
        let action_id = format!("confirm-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let info = PendingConfirmation {
            action_id: action_id.clone(),
            action_label: action_label.to_string(),
            category,
            reason,
            touch_id_required: touch_id_enabled,
            timeout_ms: self.timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            prompt_kind: meta.prompt_kind,
            confirm_label: meta.confirm_label,
            cancel_label: meta.cancel_label,
            confirm_hotkey: Some("Ctrl+Option+Return".to_string()),
        };

        let deadline = Instant::now() + self.timeout;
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
                deadline,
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
            loop {
                match guard.as_ref() {
                    Some(slot) if slot.info.action_id == action_id => {
                        if let Some(res) = slot.resolution.clone() {
                            if touch_id_enabled && matches!(res, PendingResolution::Approved(_)) {
                                self.touch_id_cancelled.store(false, Ordering::SeqCst);
                                self.authenticator.arm_cancellable_auth();
                            }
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
                    let auth_res = if self.touch_id_cancelled.load(Ordering::SeqCst) {
                        self.authenticator.arm_cancellable_auth();
                        Err(DeviceAuthError::Cancelled)
                    } else {
                        self.authenticator.authenticate_owner(&prompt)
                    };
                    self.touch_id_cancelled.store(false, Ordering::SeqCst);
                    match auth_res {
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
        self.touch_id_cancelled.store(true, Ordering::SeqCst);
        self.authenticator.cancel_active();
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
            classify_spoken_confirmation_intent("No, cancel."),
            SpokenConfirmationIntent::Reject
        );
        assert_eq!(
            classify_spoken_confirmation_intent("Do not do it."),
            SpokenConfirmationIntent::Reject
        );
        assert_eq!(
            classify_spoken_confirmation_intent("Don’t do it."),
            SpokenConfirmationIntent::Reject
        );
        assert_eq!(
            classify_spoken_confirmation_intent("لا، إلغاء."),
            SpokenConfirmationIntent::Reject
        );
        assert_eq!(
            classify_spoken_confirmation_intent("نعم تأكيد"),
            SpokenConfirmationIntent::Confirm
        );
        assert_eq!(
            classify_spoken_confirmation_intent("Yes, confirm."),
            SpokenConfirmationIntent::Confirm
        );
        assert_eq!(
            classify_spoken_confirmation_intent("It's me, just do it."),
            SpokenConfirmationIntent::Confirm
        );
        assert_eq!(
            classify_spoken_confirmation_intent("نعم، تأكيد."),
            SpokenConfirmationIntent::Confirm
        );
        assert_eq!(
            classify_spoken_confirmation_intent("what time is it?"),
            SpokenConfirmationIntent::Ambiguous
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

    #[test]
    fn domains_4_to_8_safe_vs_sensitive_classification_and_normalization() {
        let safe_cases = [
            ("set_system_setting", Some("dark_mode"), "true"),
            ("set_system_setting", Some("brightness"), "0.8"),
            ("set_system_setting", Some("night_shift"), "true"),
            ("set_system_setting", Some("true_tone"), "true"),
            ("set_system_setting", Some("lock_screen"), ""),
            ("set_system_setting", Some("display_sleep"), ""),
            ("set_system_setting", Some("caffeinate_start"), "1800"),
            ("set_system_setting", Some("battery"), ""),
            ("set_system_setting", Some("get_low_power_mode"), ""),
            ("set_system_setting", Some("open_settings_pane"), "privacy"),
            ("set_system_setting", Some("system_info"), ""),
            ("set_system_setting", Some("check_updates"), ""),
            ("set_system_setting", Some("time_machine_status"), ""),
            ("set_system_setting", Some("wifi_status"), ""),
            ("manage_network", Some("wifi_status"), ""),
            ("manage_network", Some("bluetooth_status"), ""),
            ("manage_network", Some("list_vpn"), ""),
            ("manage_network", Some("ip_info"), ""),
            ("manage_network", Some("list_network_services"), ""),
            ("manage_network", Some("speed_test"), ""),
            ("media_control", Some("set_volume"), "60"),
            ("media_control", Some("mute"), "true"),
            ("media_control", Some("switch_audio_device"), "AirPods"),
            ("media_control", Some("play_pause"), ""),
            ("media_control", Some("say"), "Hello"),
            ("media_control", Some("screenshot"), "~/Desktop/s.png"),
            ("media_control", Some("stop_recording"), ""),
            ("calendar_and_reminders", Some("list_calendars"), ""),
            ("calendar_and_reminders", Some("list_events"), "today"),
            ("calendar_and_reminders", Some("create_event"), "Standup"),
            ("calendar_and_reminders", Some("create_reminder"), "Pay bill"),
            ("calendar_and_reminders", Some("complete_reminder"), "Pay bill"),
            ("calendar_and_reminders", Some("list_notes"), ""),
            ("calendar_and_reminders", Some("create_note"), "Idea"),
            ("calendar_and_reminders", Some("append_note"), "Idea"),
            ("calendar_and_reminders", Some("set_timer"), "300"),
            ("send_message", Some("search_contacts"), "Alice"),
            ("send_message", Some("draft_email"), "Draft to Alice"),
            ("send_message", Some("list_unread_emails"), ""),
            ("send_message", Some("open_chat"), "Alice"),
            ("send_message", Some("flag_email"), "Invoice"),
            ("manage_contacts", Some("search_contacts"), "Alice"),
            ("manage_contacts", Some("create_contact"), "Alice"),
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
            ("set_system_setting", Some("sleep_computer"), "", CategoryLock::SystemAndSecurity),
            ("set_system_setting", Some("restart"), "", CategoryLock::SystemAndSecurity),
            ("set_system_setting", Some("shutdown"), "", CategoryLock::SystemAndSecurity),
            ("set_system_setting", Some("logout"), "", CategoryLock::SystemAndSecurity),
            ("set_system_setting", Some("set_low_power_mode"), "true", CategoryLock::SystemAndSecurity),
            ("set_system_setting", Some("start_backup"), "", CategoryLock::SystemAndSecurity),
            ("set_system_setting", Some("unknown_setting"), "", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("toggle_wifi"), "false", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("connect_wifi"), "Office", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("toggle_bluetooth"), "false", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("vpn_connect"), "WorkVPN", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("set_dns"), "1.1.1.1", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("set_proxy"), "127.0.0.1:8080", CategoryLock::SystemAndSecurity),
            ("manage_network", Some("set_airdrop"), "Everyone", CategoryLock::SystemAndSecurity),
            ("media_control", Some("record_screen"), "", CategoryLock::SystemAndSecurity),
            ("media_control", Some("record_audio"), "", CategoryLock::SystemAndSecurity),
            ("media_control", Some("unknown_media"), "", CategoryLock::SystemAndSecurity),
            ("calendar_and_reminders", Some("create_event_with_invites"), "Sync", CategoryLock::MessagingAndEmail),
            ("calendar_and_reminders", Some("delete_event"), "Sync", CategoryLock::FileDeletion),
            ("calendar_and_reminders", Some("delete_reminder"), "Pay bill", CategoryLock::FileDeletion),
            ("calendar_and_reminders", Some("delete_note"), "Old note", CategoryLock::FileDeletion),
            ("send_message", Some("send"), "Alice", CategoryLock::MessagingAndEmail),
            ("send_message", Some("send_email"), "alice@example.com", CategoryLock::MessagingAndEmail),
            ("send_message", Some("facetime_call"), "Alice", CategoryLock::MessagingAndEmail),
            ("send_message", Some("phone_call"), "+15550100", CategoryLock::MessagingAndEmail),
            ("send_message", Some("delete_email"), "Spam", CategoryLock::FileDeletion),
            ("manage_contacts", Some("delete_contact"), "Bob", CategoryLock::FileDeletion),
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

        // External attendees on create_event must escalate to create_event_with_invites
        let invite_op = normalize_tier1_operation(
            "calendar_and_reminders",
            Some("create_event"),
            Some(&serde_json::json!({
                "operation": "create_event",
                "title": "Design Review",
                "attendees": ["bob@example.com"]
            })),
            false,
        );
        assert_eq!(invite_op.as_deref(), Some("create_event_with_invites"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "calendar_and_reminders".to_string(),
                operation: invite_op,
                target_summary: "Design Review".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // Legacy send_message without explicit operation infers Sensitive channel operation
        let call_op = normalize_tier1_operation(
            "send_message",
            None,
            Some(&serde_json::json!({"channel": "facetime", "recipient": "Alice"})),
            false,
        );
        assert_eq!(call_op.as_deref(), Some("facetime_call"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "send_message".to_string(),
                operation: call_op,
                target_summary: "Alice".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // Legacy send_message without explicit operation or channel still routes as Sensitive `send`
        let bare_send_op = normalize_tier1_operation(
            "send_message",
            None,
            Some(&serde_json::json!({"recipient": "Alice", "body": "Hi"})),
            false,
        );
        assert_eq!(bare_send_op.as_deref(), Some("send"));

        // Canonical `operation` takes precedence over legacy `action` when both are Safe,
        // while still failing closed if legacy `action` requests a sensitive operation.
        let rec_op = normalize_tier1_operation(
            "media_control",
            Some("play_playlist"),
            Some(&serde_json::json!({"action": "record_screen", "operation": "play_playlist"})),
            false,
        );
        assert_eq!(rec_op.as_deref(), Some("record_screen"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "media_control".to_string(),
                operation: rec_op,
                target_summary: "screen".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::SystemAndSecurity,
                ..
            }
        ));

        let music_op = normalize_tier1_operation(
            "media_control",
            Some("music"),
            Some(&serde_json::json!({"action": "play_pause", "operation": "music"})),
            false,
        );
        assert_eq!(music_op.as_deref(), Some("music"));
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "media_control".to_string(),
                operation: music_op,
                target_summary: "music".to_string(),
            }),
            ActionRisk::Safe
        );

        let legacy_music_op = normalize_tier1_operation(
            "media_control",
            None,
            Some(&serde_json::json!({"action": "music"})),
            false,
        );
        assert_eq!(legacy_music_op.as_deref(), Some("music"));

        let restart_op = normalize_tier1_operation(
            "set_system_setting",
            Some("dark_mode"),
            Some(&serde_json::json!({"setting": "restart", "operation": "dark_mode"})),
            false,
        );
        assert_eq!(restart_op.as_deref(), Some("restart"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "set_system_setting".to_string(),
                operation: restart_op,
                target_summary: "restart".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::SystemAndSecurity,
                ..
            }
        ));
    }

    #[test]
    fn open_url_is_classified_safe() {
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "open_url".to_string(),
                operation: None,
                target_summary: "https://example.com".to_string(),
            }),
            ActionRisk::Safe
        );
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "open_url".to_string(),
                operation: Some("open".to_string()),
                target_summary: "rust programming".to_string(),
            }),
            ActionRisk::Safe
        );
    }

    #[test]
    fn locale_keywords_cover_major_macos_ui_languages() {
        let samples = [
            ("fr", "supprimer le fichier", "envoyer le message", "payer maintenant"),
            ("de", "datei löschen", "nachricht senden", "jetzt bezahlen"),
            ("es", "eliminar archivo", "enviar correo", "pagar ahora"),
            ("it", "elimina file", "invia messaggio", "paga ora"),
            ("pt", "apagar arquivo", "enviar mensagem", "pagar agora"),
            ("nl", "bestand verwijderen", "bericht verzenden", "nu betalen"),
            ("ru", "удалить файл", "отправить письмо", "оплатить сейчас"),
            ("uk", "видалити файл", "надіслати лист", "оплатити зараз"),
            ("tr", "dosyayı sil", "mesaj gönder", "şimdi öde"),
            ("zh", "删除文件", "发送邮件", "立即付款"),
            ("ja", "ファイルを削除", "メッセージを送信", "支払う"),
            ("ko", "파일 삭제", "메시지 보내기", "결제하기"),
            ("hi", "फ़ाइल हटाएं", "संदेश भेजें", "भुगतान करें"),
            ("id", "hapus file", "kirim pesan", "bayar sekarang"),
            ("vi", "xóa tệp", "gửi tin nhắn", "thanh toán"),
            ("th", "ลบไฟล์", "ส่งข้อความ", "ชำระเงิน"),
            ("pl", "usuń plik", "wyślij wiadomość", "zapłać teraz"),
            ("sv", "radera fil", "skicka meddelande", "betala nu"),
            ("da", "slet fil", "send besked", "betal nu"),
            ("nb", "slett fil", "send melding", "betal nå"),
            ("no", "slett fil", "send melding", "betal nå"),
            ("fi", "poista tiedosto", "lähetä viesti", "maksa nyt"),
            ("el", "διαγραφή αρχείου", "αποστολή μηνύματος", "πληρωμή τώρα"),
            ("cs", "smazat soubor", "odeslat zprávu", "zaplatit nyní"),
            ("hu", "fájl törlése", "üzenet küldése", "fizetés most"),
            ("ro", "șterge fișierul", "trimite mesaj", "plătește acum"),
            ("he", "מחק קובץ", "שלח הודעה", "שלם עכשיו"),
        ];

        for (lang, delete_text, msg_text, pay_text) in samples {
            assert_eq!(
                classify_keywords_for_locale(delete_text, Some(lang)).map(|(c, _)| c),
                Some(CategoryLock::FileDeletion),
                "expected FileDeletion for locale {lang}"
            );
            assert_eq!(
                classify_keywords_for_locale(msg_text, Some(lang)).map(|(c, _)| c),
                Some(CategoryLock::MessagingAndEmail),
                "expected MessagingAndEmail for locale {lang}"
            );
            assert_eq!(
                classify_keywords_for_locale(pay_text, Some(lang)).map(|(c, _)| c),
                Some(CategoryLock::ComputerUseSensitive),
                "expected ComputerUseSensitive for locale {lang}"
            );
        }
    }

    #[test]
    fn custom_sensitive_keywords_escalate_otherwise_safe_actions_and_respect_category_lock() {
        let custom = vec!["production deploy".to_string(), "  wire transfer ".to_string()];
        let safe_target = SensitiveActionTarget::Tool {
            name: "open_url".to_string(),
            operation: Some("open".to_string()),
            target_summary: "https://dash.example.com/wire transfer".to_string(),
        };
        assert_eq!(classify_action_risk(&safe_target), ActionRisk::Safe);
        assert!(matches!(
            classify_action_risk_with_custom_keywords(
                &safe_target,
                "Open Production Deploy dashboard",
                None,
                &custom,
            ),
            ActionRisk::Sensitive {
                category: CategoryLock::ComputerUseSensitive,
                ..
            }
        ));
        assert!(matches!(
            classify_action_risk_with_custom_keywords(
                &SensitiveActionTarget::Tool {
                    name: "open_url".to_string(),
                    operation: None,
                    target_summary: "Open webpage".to_string(),
                },
                "Open webpage",
                Some("https://example.com/wire transfer"),
                &custom,
            ),
            ActionRisk::Sensitive {
                category: CategoryLock::ComputerUseSensitive,
                ..
            }
        ));

        let auth = Arc::new(MockAuthenticator::ok());
        let engine = ConfirmationGateEngine::with_timeout(Duration::from_millis(25), auth);
        let locks = CategoryLocks {
            computer_use_sensitive: true,
            ..CategoryLocks::default()
        };
        let outcome = engine.evaluate_and_wait_with_custom_keywords(
            &safe_target,
            "Open dashboard for production deploy",
            &locks,
            false,
            CustomKeywordFilter {
                keywords: &custom,
                extra_context: None,
            },
            |_| {},
        );
        assert!(matches!(
            outcome,
            GateOutcome::CategoryLocked {
                category: CategoryLock::ComputerUseSensitive,
                ..
            }
        ));

        // manage_contacts 'create' and 'update' aliases normalize and classify as Safe
        let norm_create = normalize_tier1_operation(
            "manage_contacts",
            Some("create"),
            Some(&serde_json::json!({"given_name": "Alice"})),
            false,
        );
        assert_eq!(norm_create.as_deref(), Some("create_contact"));
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_contacts".to_string(),
                operation: norm_create,
                target_summary: "Alice".to_string(),
            }),
            ActionRisk::Safe
        );
        let norm_update = normalize_tier1_operation(
            "manage_contacts",
            Some("update"),
            Some(&serde_json::json!({"contact_id": "c-1", "phone": "+15550199"})),
            false,
        );
        assert_eq!(norm_update.as_deref(), Some("update_contact"));
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_contacts".to_string(),
                operation: norm_update,
                target_summary: "Alice".to_string(),
            }),
            ActionRisk::Safe
        );

        // Prove OnceLock invokes the locale probe at most once and reuses the cached reference.
        let slot = std::sync::OnceLock::new();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let first = cached_locale_with_probe(&slot, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("fr".to_string())
        });
        let second = cached_locale_with_probe(&slot, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("de".to_string())
        });
        assert_eq!(first, Some("fr"));
        assert_eq!(second, Some("fr"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        if let (Some(a), Some(b)) = (active_system_language_code(), active_system_language_code()) {
            assert!(std::ptr::eq(a, b));
        }
    }

    #[test]
    fn domains_2_3_4_8_new_operations_enforce_risk_classification_and_escalation() {
        // Domain 2: three_up & corners Safe; nav menu bar Safe; destructive menu item escalated Sensitive
        for op in ["three_up", "corners", "tile_three_up", "tile_corners"] {
            assert_eq!(
                classify_action_risk(&SensitiveActionTarget::Tool {
                    name: "manage_window".into(),
                    operation: Some(op.into()),
                    target_summary: "Safari".into(),
                }),
                ActionRisk::Safe
            );
        }
        let nav_menu = normalize_tier1_operation(
            "manage_window",
            Some("click_menu_bar_item"),
            Some(&serde_json::json!({"menu_path": ["File", "Export"]})),
            false,
        );
        assert_eq!(nav_menu.as_deref(), Some("click_menu_bar_item"));
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_window".into(),
                operation: nav_menu,
                target_summary: "Preview".into(),
            }),
            ActionRisk::Safe
        );
        let destructive_menu = normalize_tier1_operation(
            "manage_window",
            Some("click_menu_bar_item"),
            Some(&serde_json::json!({"menu_path": ["File", "Delete Permanently"]})),
            false,
        );
        assert_eq!(
            destructive_menu.as_deref(),
            Some("click_sensitive_menu_item_files")
        );
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_window".into(),
                operation: destructive_menu,
                target_summary: "Click menu item".into(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));
        let send_menu = normalize_tier1_operation(
            "manage_window",
            Some("click_menu_bar_item"),
            Some(&serde_json::json!({"menu_path": ["Message", "Send"]})),
            false,
        );
        assert_eq!(send_menu.as_deref(), Some("click_sensitive_menu_item_msg"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_window".into(),
                operation: send_menu,
                target_summary: "Mail".into(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));
        let eject_menu = normalize_tier1_operation(
            "manage_window",
            Some("click_menu_bar_item"),
            Some(&serde_json::json!({"menu_path": ["File", "Eject"]})),
            false,
        );
        assert_eq!(
            eject_menu.as_deref(),
            Some("click_sensitive_menu_item_security")
        );
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_window".into(),
                operation: eject_menu,
                target_summary: "Finder".into(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::SystemAndSecurity,
                ..
            }
        ));

        // Domain 3: get_finder_selection & list_disks Safe; mount_disk & eject_disk Sensitive
        for safe_op in ["get_finder_selection", "list_disks"] {
            assert_eq!(
                classify_action_risk(&SensitiveActionTarget::Tool {
                    name: "manage_files".into(),
                    operation: Some(safe_op.into()),
                    target_summary: "".into(),
                }),
                ActionRisk::Safe
            );
        }
        for sens_op in ["mount_disk", "eject_disk"] {
            assert!(matches!(
                classify_action_risk(&SensitiveActionTarget::Tool {
                    name: "manage_files".into(),
                    operation: Some(sens_op.into()),
                    target_summary: "disk4s1".into(),
                }),
                ActionRisk::Sensitive {
                    category: CategoryLock::SystemAndSecurity,
                    ..
                }
            ));
        }

        // Domain 4: stop_screen_saver Safe
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "set_system_setting".into(),
                operation: Some("stop_screen_saver".into()),
                target_summary: "".into(),
            }),
            ActionRisk::Safe
        );

        // Domain 8: archive_email & regular move_email Safe; moving to Trash escalated to FileDeletion
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "send_message".into(),
                operation: Some("archive_email".into()),
                target_summary: "Invoice".into(),
            }),
            ActionRisk::Safe
        );
        let safe_move = normalize_tier1_operation(
            "send_message",
            Some("move_email"),
            Some(&serde_json::json!({"message_id": "42", "destination_mailbox": "Projects"})),
            false,
        );
        assert_eq!(safe_move.as_deref(), Some("move_email"));
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "send_message".into(),
                operation: safe_move,
                target_summary: "Invoice".into(),
            }),
            ActionRisk::Safe
        );
        let trash_move = normalize_tier1_operation(
            "send_message",
            Some("move_email"),
            Some(&serde_json::json!({"message_id": "42", "destination_mailbox": "Trash"})),
            false,
        );
        assert_eq!(trash_move.as_deref(), Some("move_email_sensitive"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "send_message".into(),
                operation: trash_move,
                target_summary: "Invoice".into(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));
        // Whitespace destination_mailbox must NOT shadow a Trash `mailbox` arg.
        for args in [
            serde_json::json!({"message_id": "42", "destination_mailbox": "   ", "mailbox": "Trash"}),
            serde_json::json!({"message_id": "42", "destination_mailbox": "Junk Mail"}),
            serde_json::json!({"message_id": "42", "destination_mailbox": "Recycle Bin"}),
            serde_json::json!({"message_id": "42", "destination_mailbox": "Corbeille"}),
        ] {
            let escalated = normalize_tier1_operation(
                "send_message",
                Some("move_email"),
                Some(&args),
                false,
            );
            assert_eq!(escalated.as_deref(), Some("move_email_sensitive"));
        }

        // Fail-closed media_control: legacy `action: "record_screen"` cannot be downgraded by `operation`
        let rec_op = normalize_tier1_operation(
            "media_control",
            Some("play_playlist"),
            Some(&serde_json::json!({"action": "record_screen", "operation": "play_playlist"})),
            false,
        );
        assert_eq!(rec_op.as_deref(), Some("record_screen"));
    }

    #[test]
    fn issue24_confirmation_gate_and_category_locks_cover_domains_9_10b_11_and_tier3() {
        let engine = ConfirmationGateEngine::with_timeout(
            Duration::from_millis(50),
            Arc::new(MockAuthenticator::ok()),
        );
        let no_locks = CategoryLocks::default();

        // Safe bypass checks across Domains 9, 10b, 11, and Domain 7 Clock
        let safe_requests = [
            ("open_url", Some("open_url"), Some(serde_json::json!({"url": "https://example.com"}))),
            ("open_url", Some("web_search"), Some(serde_json::json!({"query": "rust"}))),
            ("open_url", Some("get_active_tab"), Some(serde_json::json!({"browser": "Safari"}))),
            ("open_url", Some("extract_page_text"), Some(serde_json::json!({"browser": "Arc"}))),
            ("open_url", Some("add_to_reading_list"), Some(serde_json::json!({"url": "https://example.com"}))),
            ("open_url", Some("run_javascript"), Some(serde_json::json!({"browser": "Safari", "js_code": "window.scrollBy(0, 400)"}))),
            ("open_url", Some("run_javascript"), Some(serde_json::json!({"browser": "Google Chrome", "js_code": "document.title"}))),
            ("list_shortcuts", None, None),
            ("show_native_prompt", Some("alert"), Some(serde_json::json!({"message": "Hi"}))),
            ("lookup_definition", None, Some(serde_json::json!({"word": "serendipity"}))),
            ("open_maps", Some("directions"), Some(serde_json::json!({"destination": "Cairo"}))),
            ("open_weather", Some("current"), Some(serde_json::json!({"location": "Cairo"}))),
            ("open_find_my", None, Some(serde_json::json!({"target": "items"}))),
            ("open_podcasts", None, None),
            ("manage_photos", Some("search_photos"), Some(serde_json::json!({"query": "beach"}))),
            ("manage_photos", Some("start_slideshow"), Some(serde_json::json!({"album_name": "Favorites"}))),
            ("open_book", None, Some(serde_json::json!({"book_title": "Dune"}))),
            ("play_audiobook", None, Some(serde_json::json!({"book_title": "Dune"}))),
            ("play_podcast", None, Some(serde_json::json!({"podcast_name": "Acquired"}))),
            ("calendar_and_reminders", Some("pause_timer"), None),
            ("calendar_and_reminders", Some("resume_timer"), None),
            ("calendar_and_reminders", Some("cancel_timer"), None),
            ("calendar_and_reminders", Some("update_alarm"), None),
            ("calendar_and_reminders", Some("snooze_alarm"), None),
            ("calendar_and_reminders", Some("dismiss_alarm"), None),
            ("calendar_and_reminders", Some("start_stopwatch"), None),
            ("calendar_and_reminders", Some("stop_stopwatch"), None),
            ("calendar_and_reminders", Some("lap_stopwatch"), None),
            ("calendar_and_reminders", Some("reset_stopwatch"), None),
        ];
        for (tool, op, args) in safe_requests {
            let norm_op = normalize_tier1_operation(tool, op, args.as_ref(), false);
            let target = SensitiveActionTarget::Tool {
                name: tool.into(),
                operation: norm_op,
                target_summary: "test".into(),
            };
            assert_eq!(
                engine.evaluate_and_wait(&target, tool, &no_locks, false, |_| {}),
                GateOutcome::SafeAllowed,
                "expected SafeAllowed for {tool}:{op:?}"
            );
        }

        // Sensitive gating & Category Lock checks (fail-closed)
        let sensitive_requests = [
            ("open_url", Some("run_javascript"), Some(serde_json::json!({"js_code": "document.querySelector('video').pause()"})), CategoryLock::SystemAndSecurity),
            ("open_url", Some("open_url"), Some(serde_json::json!({"url": "https://example.com", "js_code": "alert(1)"})), CategoryLock::SystemAndSecurity),
            ("open_url", Some("run_safe_javascript"), Some(serde_json::json!({"js_code": "document.cookie"})), CategoryLock::SystemAndSecurity),
            ("open_url", Some("run_javascript"), Some(serde_json::json!({})), CategoryLock::SystemAndSecurity),
            ("run_shortcut", None, Some(serde_json::json!({"shortcut_name": "Work space"})), CategoryLock::SystemAndSecurity),
            ("run_terminal_command", None, Some(serde_json::json!({"command": "cargo test"})), CategoryLock::SystemAndSecurity),
            ("connect_screen_sharing", None, Some(serde_json::json!({"host": "mac-mini.local"})), CategoryLock::SystemAndSecurity),
            ("control_home", None, Some(serde_json::json!({"home_url": "home://scene/night"})), CategoryLock::SystemAndSecurity),
            ("manage_photos", Some("export_photos"), Some(serde_json::json!({"query": "beach", "dest_dir": "~/Desktop"})), CategoryLock::SystemAndSecurity),
            ("manage_photos", Some("delete_photos"), Some(serde_json::json!({"album_name": "Temp"})), CategoryLock::FileDeletion),
            ("calendar_and_reminders", Some("delete_alarm"), Some(serde_json::json!({"title": "7am"})), CategoryLock::FileDeletion),
            ("manage_network", Some("toggle_bluetooth"), Some(serde_json::json!({"enabled": false})), CategoryLock::SystemAndSecurity),
            ("manage_network", Some("set_airdrop"), Some(serde_json::json!({"mode": "Everyone"})), CategoryLock::SystemAndSecurity),
            ("media_control", Some("record_voice_memo"), Some(serde_json::json!({"title": "Note"})), CategoryLock::SystemAndSecurity),
            ("media_control", Some("play"), Some(serde_json::json!({"action": "record_voice_memo", "operation": "play"})), CategoryLock::SystemAndSecurity),
        ];
        for (tool, op, args, expected_lock) in sensitive_requests {
            let norm_op = normalize_tier1_operation(tool, op, args.as_ref(), false);
            let target = SensitiveActionTarget::Tool {
                name: tool.into(),
                operation: norm_op.clone(),
                target_summary: "test".into(),
            };
            match classify_action_risk(&target) {
                ActionRisk::Sensitive { category, .. } => {
                    assert_eq!(category, expected_lock, "wrong lock for {tool}:{norm_op:?}");
                }
                ActionRisk::Safe => panic!("expected Sensitive for {tool}:{op:?}"),
            }
            let mut locks = CategoryLocks::default();
            locks.set_locked(expected_lock, true);
            assert!(
                matches!(
                    engine.evaluate_and_wait(&target, tool, &locks, false, |_| {}),
                    GateOutcome::CategoryLocked { category, .. } if category == expected_lock
                ),
                "expected CategoryLocked for {tool}:{op:?}"
            );
        }
    }

    #[test]
    fn cancel_active_immediately_cancels_in_flight_touch_id_authentication() {
        struct BlockingFakeAuthenticator {
            entered: Arc<(Mutex<bool>, Condvar)>,
            cancelled: Arc<(Mutex<bool>, Condvar)>,
            cancel_calls: Arc<AtomicU64>,
        }

        impl DeviceAuthenticator for BlockingFakeAuthenticator {
            fn authenticate_owner(&self, _reason: &str) -> Result<(), DeviceAuthError> {
                if let Ok(mut g) = self.entered.0.lock() {
                    *g = true;
                    self.entered.1.notify_all();
                }
                let Ok(mut c) = self.cancelled.0.lock() else {
                    return Err(DeviceAuthError::Failed("poisoned".to_string()));
                };
                let deadline = Instant::now() + Duration::from_secs(5);
                while !*c {
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        return Err(DeviceAuthError::Failed("did not cancel promptly".to_string()));
                    };
                    let Ok((next, _)) = self.cancelled.1.wait_timeout(c, rem) else {
                        return Err(DeviceAuthError::Failed("poisoned".to_string()));
                    };
                    c = next;
                }
                Err(DeviceAuthError::Cancelled)
            }

            fn cancel_active(&self) {
                self.cancel_calls.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut c) = self.cancelled.0.lock() {
                    *c = true;
                    self.cancelled.1.notify_all();
                }
            }
        }

        let auth = Arc::new(BlockingFakeAuthenticator {
            entered: Arc::new((Mutex::new(false), Condvar::new())),
            cancelled: Arc::new((Mutex::new(false), Condvar::new())),
            cancel_calls: Arc::new(AtomicU64::new(0)),
        });
        let entered = auth.entered.clone();
        let cancel_calls = auth.cancel_calls.clone();
        let engine = Arc::new(ConfirmationGateEngine::new(auth));

        let engine_t = engine.clone();
        let target = SensitiveActionTarget::Tool {
            name: "trash_file".into(),
            operation: None,
            target_summary: "doc.pdf".into(),
        };
        let handle = std::thread::spawn(move || {
            engine_t.evaluate_and_wait(&target, "trash doc.pdf", &CategoryLocks::default(), true, |p| {
                assert!(engine_t.submit_hud_decision(&p.action_id, true).unwrap());
            })
        });

        {
            let mut g = entered.0.lock().unwrap();
            let dl = Instant::now() + Duration::from_secs(2);
            while !*g {
                let rem = dl.checked_duration_since(Instant::now()).expect("Touch ID entered");
                g = entered.1.wait_timeout(g, rem).unwrap().0;
            }
        }

        let cancel_start = Instant::now();
        engine.cancel_active("kill_switch");
        let outcome = handle.join().unwrap();
        assert!(cancel_start.elapsed() < Duration::from_millis(500));
        assert!(cancel_calls.load(Ordering::SeqCst) >= 1);
        assert!(matches!(outcome, GateOutcome::Rejected { .. }));
    }

    #[test]
    fn set_system_setting_low_power_mode_parity_rejects_boolean_and_mutation_overrides() {
        let mutating_cases = [
            (
                Some("get_low_power_mode"),
                serde_json::json!({"setting": "get_low_power_mode", "value": true}),
            ),
            (
                Some("low_power_mode"),
                serde_json::json!({"setting": "low_power_mode", "enabled": true, "operation": "status"}),
            ),
            (
                Some("low_power_mode"),
                serde_json::json!({"setting": "low_power_mode", "operation": "status", "value": "on"}),
            ),
            (
                Some("low_power_mode"),
                serde_json::json!({"setting": "low_power_mode", "value": 1}),
            ),
        ];
        for (op, args) in mutating_cases {
            let norm = normalize_tier1_operation("set_system_setting", op, Some(&args), false);
            assert_eq!(
                norm.as_deref(),
                Some("set_low_power_mode"),
                "expected mutation escalation for args={args}"
            );
        }

        let safe_status = serde_json::json!({"setting": "low_power_mode", "value": "info"});
        assert_eq!(
            normalize_tier1_operation("set_system_setting", Some("low_power_mode"), Some(&safe_status), false).as_deref(),
            Some("get_low_power_mode")
        );
    }

    #[test]
    fn traditional_chinese_keywords_are_gated_for_zh_tw_hk_and_zh() {
        for locale in ["zh", "zh-TW", "zh-HK", "zh-Hant"] {
            assert_eq!(
                classify_keywords_for_locale("刪除檔案", Some(locale)).map(|(c, _)| c),
                Some(CategoryLock::FileDeletion),
                "expected FileDeletion for locale={locale}"
            );
            assert_eq!(
                classify_keywords_for_locale("傳送訊息", Some(locale)).map(|(c, _)| c),
                Some(CategoryLock::MessagingAndEmail),
                "expected MessagingAndEmail for locale={locale}"
            );
            assert_eq!(
                classify_keywords_for_locale("撥打電話", Some(locale)).map(|(c, _)| c),
                Some(CategoryLock::MessagingAndEmail),
                "expected MessagingAndEmail for 撥打 locale={locale}"
            );
            assert_eq!(
                classify_keywords_for_locale("確認轉帳", Some(locale)).map(|(c, _)| c),
                Some(CategoryLock::ComputerUseSensitive),
                "expected ComputerUseSensitive for locale={locale}"
            );
            assert_eq!(
                classify_keywords_for_locale("重新啟動", Some(locale)).map(|(c, _)| c),
                Some(CategoryLock::SystemAndSecurity),
                "expected SystemAndSecurity for locale={locale}"
            );
        }
    }
}
