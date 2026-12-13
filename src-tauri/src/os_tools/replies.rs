use super::files::FileMetadataInfo;
use super::windows::{SnapPreset, SpacesView, WindowInfo};
use super::OsToolError;

pub fn msg(ar: bool, en: String, ar_text: String) -> String {
    if ar {
        ar_text
    } else {
        en
    }
}

pub fn format_error(ar: bool, err: OsToolError) -> String {
    if !ar {
        return err.to_string();
    }
    match err {
        OsToolError::Aborted(reason) => format!("تم إيقاف التنفيذ: {reason}"),
        OsToolError::InputSimulation(m) => format!("تعذر إرسال الإدخال: {m}"),
        OsToolError::InvalidInput(m) => format!("مدخلات غير صالحة: {m}"),
        OsToolError::PermissionDenied(m) => format!("يلزم منح الإذن المطلوب: {m}"),
        OsToolError::Execution(m) => format!("تعذر تنفيذ الأداة: {m}"),
    }
}

pub fn open_app(ar: bool, app: &str) -> String {
    msg(ar, format!("Opened {app}."), format!("تم فتح {app}."))
}

pub fn quit_app(ar: bool, app: &str, force: bool) -> String {
    if force {
        msg(
            ar,
            format!("Force quit {app}."),
            format!("تم الإنهاء الإجباري لتطبيق {app}."),
        )
    } else {
        msg(ar, format!("Quit {app}."), format!("تم إغلاق {app}."))
    }
}

pub fn running_apps(ar: bool, names: &[String]) -> String {
    if names.is_empty() {
        return msg(
            ar,
            "No regular applications are running.".to_string(),
            "لا توجد تطبيقات مفتوحة حاليًا.".to_string(),
        );
    }
    let joined = names.join(", ");
    msg(
        ar,
        format!("Running apps: {joined}."),
        format!("التطبيقات المفتوحة: {joined}."),
    )
}

pub fn frontmost_app(ar: bool, name: Option<&str>) -> String {
    match name {
        Some(n) => msg(
            ar,
            format!("Frontmost app is {n}."),
            format!("التطبيق النشط حاليًا هو {n}."),
        ),
        None => msg(
            ar,
            "No frontmost application found.".to_string(),
            "لم يتم العثور على تطبيق نشط.".to_string(),
        ),
    }
}

pub fn installed_apps(ar: bool, apps: &[String]) -> String {
    if apps.is_empty() {
        return msg(
            ar,
            "No matching installed applications found.".to_string(),
            "لم يتم العثور على تطبيقات مثبتة مطابقة.".to_string(),
        );
    }
    let preview = apps.iter().take(15).cloned().collect::<Vec<_>>().join(", ");
    msg(
        ar,
        format!("Found {} installed apps: {preview}.", apps.len()),
        format!("تم العثور على {} تطبيقات مثبتة: {preview}.", apps.len()),
    )
}

pub fn app_visibility(ar: bool, app: &str, visible: bool) -> String {
    if visible {
        msg(ar, format!("Showed {app}."), format!("تم إظهار {app}."))
    } else {
        msg(ar, format!("Hid {app}."), format!("تم إخفاء {app}."))
    }
}

pub fn hid_other_apps(ar: bool, count: usize) -> String {
    msg(
        ar,
        format!("Hid {count} other applications."),
        format!("تم إخفاء {count} تطبيقات أخرى."),
    )
}

pub fn login_items(ar: bool, items: &[String]) -> String {
    if items.is_empty() {
        return msg(
            ar,
            "No login items configured.".to_string(),
            "لا توجد عناصر بدء تشغيل.".to_string(),
        );
    }
    let joined = items.join(", ");
    msg(
        ar,
        format!("Login items: {joined}."),
        format!("عناصر بدء التشغيل: {joined}."),
    )
}

pub fn login_item_changed(ar: bool, name: &str, added: bool) -> String {
    if added {
        msg(
            ar,
            format!("Added login item {name}."),
            format!("تمت إضافة {name} إلى عناصر بدء التشغيل."),
        )
    } else {
        msg(
            ar,
            format!("Removed login item {name}."),
            format!("تمت إزالة {name} من عناصر بدء التشغيل."),
        )
    }
}

pub fn typed_text(ar: bool) -> String {
    msg(
        ar,
        "Typed requested text.".to_string(),
        "تمت كتابة النص المطلوب.".to_string(),
    )
}

pub fn sent_keystroke(ar: bool, key: &str) -> String {
    msg(
        ar,
        format!("Sent keystroke {key}."),
        format!("تم إرسال ضغطة المفتاح {key}."),
    )
}

pub fn snap_window(ar: bool, app: &str, preset: SnapPreset) -> String {
    msg(
        ar,
        format!("Snapped {app} window to {}.", preset.label()),
        format!("تمت محاذاة نافذة {app} إلى {}.", preset.label_ar()),
    )
}

pub fn list_windows(ar: bool, wins: &[WindowInfo]) -> String {
    if wins.is_empty() {
        return msg(
            ar,
            "No open windows matched.".to_string(),
            "لا توجد نوافذ مفتوحة مطابقة.".to_string(),
        );
    }
    let summary = wins
        .iter()
        .take(12)
        .map(|w| {
            if w.title.is_empty() {
                w.owner_name.clone()
            } else {
                format!("{}: {}", w.owner_name, w.title)
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    msg(
        ar,
        format!("Open windows ({}): {summary}.", wins.len()),
        format!("النوافذ المفتوحة ({}): {summary}.", wins.len()),
    )
}

pub fn focus_window(ar: bool, focused: &str) -> String {
    msg(
        ar,
        format!("Focused window {focused}."),
        format!("تم التركيز على نافذة {focused}."),
    )
}

pub fn resize_window(ar: bool, app: &str) -> String {
    msg(
        ar,
        format!("Resized window for {app}."),
        format!("تم تغيير حجم نافذة {app}."),
    )
}

pub fn tile_two_up(ar: bool, left: &str, right: &str) -> String {
    msg(
        ar,
        format!("Tiled {left} on the left and {right} on the right."),
        format!("تم ترتيب {left} على اليسار و{right} على اليمين."),
    )
}

pub fn window_minimized(ar: bool, app: &str, minimized: bool) -> String {
    if minimized {
        msg(
            ar,
            format!("Minimized {app} window."),
            format!("تم تصغير نافذة {app}."),
        )
    } else {
        msg(
            ar,
            format!("Restored {app} window."),
            format!("تمت استعادة نافذة {app}."),
        )
    }
}

pub fn closed_window(ar: bool, app: &str) -> String {
    msg(
        ar,
        format!("Closed {app} window."),
        format!("تم إغلاق نافذة {app}."),
    )
}

pub fn toggle_fullscreen(ar: bool, app: &str, active: bool) -> String {
    if active {
        msg(
            ar,
            format!("Entered full screen for {app}."),
            format!("تم تفعيل وضع ملء الشاشة لتطبيق {app}."),
        )
    } else {
        msg(
            ar,
            format!("Exited full screen for {app}."),
            format!("تم إنهاء وضع ملء الشاشة لتطبيق {app}."),
        )
    }
}

pub fn spaces_view(ar: bool, view: SpacesView) -> String {
    match view {
        SpacesView::Desktop => msg(
            ar,
            "Triggered Show Desktop.".to_string(),
            "تم إظهار سطح المكتب.".to_string(),
        ),
        SpacesView::MissionControl => msg(
            ar,
            "Opened Mission Control.".to_string(),
            "تم فتح Mission Control.".to_string(),
        ),
        SpacesView::AppExpose => msg(
            ar,
            "Opened App Exposé.".to_string(),
            "تم فتح App Exposé.".to_string(),
        ),
    }
}

pub fn stage_manager(ar: bool, enabled: bool) -> String {
    if enabled {
        msg(
            ar,
            "Stage Manager enabled.".to_string(),
            "تم تفعيل منظم الواجهة.".to_string(),
        )
    } else {
        msg(
            ar,
            "Stage Manager disabled.".to_string(),
            "تم إيقاف منظم الواجهة.".to_string(),
        )
    }
}

pub fn search_no_match(ar: bool, query: &str) -> String {
    msg(
        ar,
        format!("No files found matching '{query}'."),
        format!("لم يتم العثور على ملفات مطابقة لـ '{query}'."),
    )
}

pub fn search_matches(ar: bool, matches: &[String]) -> String {
    let preview = matches.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    msg(
        ar,
        format!("Found {} matching files: {preview}.", matches.len()),
        format!("تم العثور على {} ملفات: {preview}.", matches.len()),
    )
}

pub fn file_metadata(ar: bool, meta: &FileMetadataInfo) -> String {
    if ar {
        let kind_ar = if meta.is_dir { "مجلد" } else { "ملف" };
        format!("{} ({kind_ar}، {} بايت).", meta.path, meta.size_bytes)
    } else {
        let kind = meta
            .kind
            .as_deref()
            .unwrap_or(if meta.is_dir { "folder" } else { "file" });
        format!("{} ({kind}, {} bytes).", meta.path, meta.size_bytes)
    }
}

pub fn opened_path(ar: bool, path: &str) -> String {
    msg(ar, format!("Opened {path}."), format!("تم فتح {path}."))
}

pub fn revealed_path(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Revealed {path} in Finder."),
        format!("تم إظهار {path} في Finder."),
    )
}

pub fn created_folder(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Created folder {path}."),
        format!("تم إنشاء المجلد {path}."),
    )
}

pub fn copied_path(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Copied to {path}."),
        format!("تم النسخ إلى {path}."),
    )
}

pub fn moved_path(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Moved to {path}."),
        format!("تم النقل إلى {path}."),
    )
}

pub fn trashed_paths(ar: bool, paths: &[String]) -> String {
    let joined = paths.join(", ");
    msg(
        ar,
        format!("Moved to Trash: {joined}."),
        format!("تم النقل إلى سلة المهملات: {joined}."),
    )
}

pub fn emptied_trash(ar: bool) -> String {
    msg(
        ar,
        "Trash emptied.".to_string(),
        "تم إفراغ سلة المهملات.".to_string(),
    )
}

pub fn compressed_archive(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Created archive {path}."),
        format!("تم إنشاء الأرشيف {path}."),
    )
}

pub fn converted_image(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Converted image to {path}."),
        format!("تم تحويل الصورة إلى {path}."),
    )
}

pub fn converted_document(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Converted document to {path}."),
        format!("تم تحويل المستند إلى {path}."),
    )
}

pub fn clipboard_read(ar: bool, content: Option<String>) -> String {
    match content {
        Some(text) if !text.is_empty() => {
            let concise = if text.chars().count() > 200 {
                let truncated: String = text.chars().take(200).collect();
                format!("{truncated}...")
            } else {
                text
            };
            msg(
                ar,
                format!("Clipboard contents: {concise}"),
                format!("محتوى الحافظة: {concise}"),
            )
        }
        _ => msg(
            ar,
            "Clipboard is empty.".to_string(),
            "الحافظة فارغة.".to_string(),
        ),
    }
}

pub fn clipboard_written(ar: bool) -> String {
    msg(
        ar,
        "Copied text to clipboard.".to_string(),
        "تم نسخ النص إلى الحافظة.".to_string(),
    )
}

pub fn sent_notification(ar: bool, title: &str) -> String {
    msg(
        ar,
        format!("Sent notification '{title}'."),
        format!("تم إرسال الإشعار '{title}'."),
    )
}
