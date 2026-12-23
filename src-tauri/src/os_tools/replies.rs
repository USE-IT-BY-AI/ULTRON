use super::browser::ActiveTabInfo;
use super::calendar::{CalendarEventInfo, ClockOp, ClockOutcome, NoteContent, NoteSummary, ReminderInfo};
use super::communication::{CallKind, ContactInfo, EmailSummary};
use super::domain11::{DefinitionResult, FindMyTarget, PhotoItem};
use super::files::FileMetadataInfo;
use super::media::{AudioDeviceInfo, AudioVolumeState};
use super::network::{ProxyInfo, SpeedTestResult};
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

pub fn locked_screen(ar: bool) -> String {
    msg(
        ar,
        "Locked the screen.".to_string(),
        "تم قفل الشاشة.".to_string(),
    )
}

pub fn display_asleep(ar: bool) -> String {
    msg(
        ar,
        "Put the display to sleep.".to_string(),
        "تم إطفاء الشاشة في وضع السكون.".to_string(),
    )
}

pub fn power_action(ar: bool, label_en: &str, label_ar: &str) -> String {
    msg(
        ar,
        format!("Executed power action: {label_en}."),
        format!("تم تنفيذ أمر الطاقة: {label_ar}."),
    )
}

pub fn caffeinate_started(ar: bool, secs: u64) -> String {
    msg(
        ar,
        format!("Keeping Mac awake for {secs} seconds."),
        format!("تم تفعيل منع سكون الجهاز لمدة {secs} ثانية."),
    )
}

pub fn caffeinate_stopped(ar: bool, stopped: bool) -> String {
    if stopped {
        msg(
            ar,
            "Stopped keeping Mac awake.".to_string(),
            "تم إيقاف منع السكون.".to_string(),
        )
    } else {
        msg(
            ar,
            "Keep-awake timer was not active.".to_string(),
            "لم يكن مؤقت منع السكون نشطًا.".to_string(),
        )
    }
}

pub fn dark_mode(ar: bool, enabled: bool) -> String {
    if enabled {
        msg(
            ar,
            "Dark Mode enabled.".to_string(),
            "تم تفعيل الوضع الداكن.".to_string(),
        )
    } else {
        msg(
            ar,
            "Dark Mode disabled.".to_string(),
            "تم إيقاف الوضع الداكن.".to_string(),
        )
    }
}

pub fn brightness(ar: bool, level: Option<f32>, delta: Option<f32>) -> String {
    if let Some(level) = level {
        let pct = (level.clamp(0.0, 1.0) * 100.0).round() as u32;
        return msg(
            ar,
            format!("Display brightness set to {pct}%."),
            format!("تم ضبط سطوع الشاشة على {pct}%."),
        );
    }
    if delta.unwrap_or(0.1) >= 0.0 {
        msg(
            ar,
            "Increased display brightness.".to_string(),
            "تم رفع سطوع الشاشة.".to_string(),
        )
    } else {
        msg(
            ar,
            "Decreased display brightness.".to_string(),
            "تم خفض سطوع الشاشة.".to_string(),
        )
    }
}

pub fn feature_toggled(ar: bool, name_en: &str, name_ar: &str, enabled: bool) -> String {
    if enabled {
        msg(
            ar,
            format!("{name_en} enabled."),
            format!("تم تفعيل {name_ar}."),
        )
    } else {
        msg(
            ar,
            format!("{name_en} disabled."),
            format!("تم إيقاف {name_ar}."),
        )
    }
}

pub fn feature_toggled_or_opened(
    ar: bool,
    name_en: &str,
    name_ar: &str,
    enabled: bool,
    opened_settings_only: bool,
) -> String {
    if opened_settings_only {
        return msg(
            ar,
            format!("Opened System Settings for {name_en}."),
            format!("تم فتح إعدادات النظام لضبط {name_ar}."),
        );
    }
    feature_toggled(ar, name_en, name_ar, enabled)
}

pub fn low_power_mode(ar: bool, state: Option<bool>) -> String {
    match state {
        Some(true) => msg(
            ar,
            "Low Power Mode is enabled.".to_string(),
            "وضع الطاقة المنخفضة مفعّل.".to_string(),
        ),
        Some(false) => msg(
            ar,
            "Low Power Mode is disabled.".to_string(),
            "وضع الطاقة المنخفضة متوقف.".to_string(),
        ),
        None => msg(
            ar,
            "Low Power Mode status is unavailable.".to_string(),
            "حالة وضع الطاقة المنخفضة غير متاحة.".to_string(),
        ),
    }
}

pub fn text_status(ar: bool, prefix_ar: &str, value: &str) -> String {
    msg(
        ar,
        value.to_string(),
        format!("{prefix_ar}: {value}."),
    )
}

pub fn bluetooth_status(ar: bool, enabled: bool) -> String {
    if enabled {
        msg(
            ar,
            "Bluetooth is On.".to_string(),
            "البلوتوث قيد التشغيل.".to_string(),
        )
    } else {
        msg(
            ar,
            "Bluetooth is Off.".to_string(),
            "البلوتوث متوقف.".to_string(),
        )
    }
}

pub fn dns_listed(ar: bool, service: &str, servers: &[String]) -> String {
    if servers.is_empty() {
        msg(
            ar,
            format!("DNS on {service} is automatic (DHCP)."),
            format!("خوادم أسماء النطاقات لخدمة {service} تلقائية."),
        )
    } else {
        let joined = servers.join(", ");
        msg(
            ar,
            format!("DNS servers on {service}: {joined}."),
            format!("خوادم أسماء النطاقات لخدمة {service}: {joined}."),
        )
    }
}

pub fn dns_updated(ar: bool, service: &str) -> String {
    msg(
        ar,
        format!("Updated DNS servers for {service}."),
        format!("تم تحديث خوادم أسماء النطاقات لخدمة {service}."),
    )
}

pub fn proxy_info(ar: bool, info: &ProxyInfo) -> String {
    if !info.enabled {
        return msg(
            ar,
            format!("Web proxy on {} is disabled.", info.service),
            format!("الوسيط الشبكي لخدمة {} متوقف.", info.service),
        );
    }
    let endpoint = match (&info.server, &info.port) {
        (Some(s), Some(p)) => format!("{s}:{p}"),
        (Some(s), None) => s.clone(),
        _ => "configured".to_string(),
    };
    msg(
        ar,
        format!("Web proxy on {} is enabled ({endpoint}).", info.service),
        format!("الوسيط الشبكي لخدمة {} مفعّل ({endpoint}).", info.service),
    )
}

pub fn location_current(ar: bool, location: &str) -> String {
    msg(
        ar,
        format!("Current network location: {location}."),
        format!("موقع الشبكة الحالي: {location}."),
    )
}

pub fn airdrop_set(ar: bool, mode: &str) -> String {
    let mode_ar = match mode {
        "Off" => "متوقف",
        "Contacts Only" => "جهات الاتصال فقط",
        "Everyone" => "الجميع",
        other => other,
    };
    msg(
        ar,
        format!("Set AirDrop mode to {mode}."),
        format!("تم ضبط الإرسال السريع على {mode_ar}."),
    )
}

pub fn speed_test_result(ar: bool, res: &SpeedTestResult) -> String {
    if let (Some(dl), Some(ul)) = (res.download_mbps, res.upload_mbps) {
        if let Some(rpm) = res.responsiveness_rpm {
            return msg(
                ar,
                format!(
                    "Download {dl:.1} Mbps, Upload {ul:.1} Mbps, Responsiveness {rpm:.0} RPM."
                ),
                format!(
                    "سرعة التنزيل {dl:.1} ميجابت/ث، والرفع {ul:.1} ميجابت/ث، والاستجابة {rpm:.0}."
                ),
            );
        }
        return msg(
            ar,
            format!("Download {dl:.1} Mbps, Upload {ul:.1} Mbps."),
            format!("سرعة التنزيل {dl:.1} ميجابت/ث، والرفع {ul:.1} ميجابت/ث."),
        );
    }
    let text = res.fallback_text.as_deref().unwrap_or("Completed");
    msg(
        ar,
        text.to_string(),
        format!("نتيجة اختبار السرعة: {text}."),
    )
}

pub fn clock_result(ar: bool, is_timer: bool, outcome: &ClockOutcome) -> String {
    if outcome.opened_clock_only {
        return if is_timer {
            msg(
                ar,
                format!("Opened Clock app to set timer ({}).", outcome.target),
                format!("تم فتح تطبيق الساعة لضبط المؤقت ({}).", outcome.target),
            )
        } else {
            msg(
                ar,
                format!("Opened Clock app to set alarm ({}).", outcome.target),
                format!("تم فتح تطبيق الساعة لضبط المنبه ({}).", outcome.target),
            )
        };
    }
    if is_timer {
        msg(
            ar,
            format!("Timer set for {}.", outcome.target),
            format!("تم ضبط المؤقت على {}.", outcome.target),
        )
    } else {
        msg(
            ar,
            format!("Alarm configured for {}.", outcome.target),
            format!("تم ضبط المنبه على {}.", outcome.target),
        )
    }
}

pub fn wallpaper_set(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Updated desktop wallpaper to {path}."),
        format!("تم تغيير خلفية سطح المكتب إلى {path}."),
    )
}

pub fn dock_updated(ar: bool, summary: &str) -> String {
    msg(
        ar,
        format!("Updated Dock settings: {summary}."),
        format!("تم تحديث إعدادات شريط التطبيقات: {summary}."),
    )
}

pub fn screen_saver_started(ar: bool) -> String {
    msg(
        ar,
        "Started the screen saver.".to_string(),
        "تم تشغيل شاشة التوقف.".to_string(),
    )
}

pub fn screen_saver_stopped(ar: bool) -> String {
    msg(
        ar,
        "Stopped the screen saver.".to_string(),
        "تم إيقاف شاشة التوقف.".to_string(),
    )
}

pub fn tile_layout(ar: bool, layout: &str, apps: &[String]) -> String {
    let joined = apps.join(", ");
    msg(
        ar,
        format!("Tiled windows ({layout}): {joined}."),
        format!("تم ترتيب النوافذ ({layout}): {joined}."),
    )
}

pub fn clicked_menu_bar_item(ar: bool, app: &str, menu_path: &[String]) -> String {
    let joined = menu_path.join(" > ");
    msg(
        ar,
        format!("Clicked menu item {joined} in {app}."),
        format!("تم النقر على عنصر القائمة {joined} في {app}."),
    )
}

pub fn finder_selection(ar: bool, paths: &[String]) -> String {
    if paths.is_empty() {
        return msg(
            ar,
            "No items are currently selected in Finder.".to_string(),
            "لا توجد عناصر محددة حاليًا في Finder.".to_string(),
        );
    }
    let joined = paths.join(", ");
    msg(
        ar,
        format!("Finder selection ({}): {joined}.", paths.len()),
        format!("العناصر المحددة في Finder ({}): {joined}.", paths.len()),
    )
}

pub fn disks_listed(ar: bool, disks: &[String]) -> String {
    if disks.is_empty() {
        return msg(
            ar,
            "No disks found.".to_string(),
            "لم يتم العثور على أقراص.".to_string(),
        );
    }
    let preview = disks.iter().take(12).cloned().collect::<Vec<_>>().join("; ");
    msg(
        ar,
        format!("Disks: {preview}."),
        format!("الأقراص: {preview}."),
    )
}

pub fn disk_mounted(ar: bool, disk: &str) -> String {
    msg(
        ar,
        format!("Mounted disk {disk}."),
        format!("تم توصيل القرص {disk}."),
    )
}

pub fn disk_ejected(ar: bool, disk: &str) -> String {
    msg(
        ar,
        format!("Ejected disk {disk}."),
        format!("تم إخراج القرص {disk}."),
    )
}

pub fn email_archived(ar: bool, subject: &str) -> String {
    msg(
        ar,
        format!("Archived email '{subject}'."),
        format!("تمت أرشفة رسالة البريد '{subject}'."),
    )
}

pub fn email_moved(ar: bool, subject: &str, mailbox: &str) -> String {
    msg(
        ar,
        format!("Moved email '{subject}' to {mailbox}."),
        format!("تم نقل رسالة البريد '{subject}' إلى {mailbox}."),
    )
}

pub fn opened_settings_pane(ar: bool, pane: &str) -> String {
    msg(
        ar,
        format!("Opened System Settings: {pane}."),
        format!("تم فتح إعدادات النظام لقسم {pane}."),
    )
}

pub fn wifi_connected(ar: bool, ssid: &str) -> String {
    msg(
        ar,
        format!("Connected to Wi-Fi network {ssid}."),
        format!("تم الاتصال بشبكة الواي فاي {ssid}."),
    )
}

pub fn vpn_changed(ar: bool, name: &str, connected: bool) -> String {
    if connected {
        msg(
            ar,
            format!("Connecting VPN '{name}'."),
            format!("تم بدء الاتصال بالشبكة الخاصة '{name}'."),
        )
    } else {
        msg(
            ar,
            format!("Disconnected VPN '{name}'."),
            format!("تم قطع الاتصال بالشبكة الخاصة '{name}'."),
        )
    }
}

pub fn string_list(ar: bool, empty_en: &str, empty_ar: &str, prefix_en: &str, prefix_ar: &str, items: &[String]) -> String {
    if items.is_empty() {
        return msg(ar, empty_en.to_string(), empty_ar.to_string());
    }
    let joined = items.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
    msg(
        ar,
        format!("{prefix_en}: {joined}."),
        format!("{prefix_ar}: {joined}."),
    )
}

pub fn volume_state(ar: bool, state: &AudioVolumeState) -> String {
    if ar {
        let mute_ar = if state.muted { "مكتوم" } else { "غير مكتوم" };
        format!("مستوى الصوت {}% ({mute_ar}).", state.output_volume)
    } else {
        let mute_en = if state.muted { "muted" } else { "unmuted" };
        format!("Volume is {}% ({mute_en}).", state.output_volume)
    }
}

pub fn volume_set(ar: bool, vol: u8) -> String {
    msg(
        ar,
        format!("Volume set to {vol}%."),
        format!("تم ضبط مستوى الصوت على {vol}%."),
    )
}

pub fn mic_volume_set(ar: bool, vol: u8) -> String {
    msg(
        ar,
        format!("Microphone volume set to {vol}%."),
        format!("تم ضبط مستوى الميكروفون على {vol}%."),
    )
}

pub fn audio_devices(ar: bool, devices: &[AudioDeviceInfo]) -> String {
    if devices.is_empty() {
        return msg(
            ar,
            "No audio devices found.".to_string(),
            "لم يتم العثور على أجهزة صوت.".to_string(),
        );
    }
    let names = devices
        .iter()
        .take(10)
        .map(|d| d.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    msg(
        ar,
        format!("Audio devices: {names}."),
        format!("أجهزة الصوت المتاحة: {names}."),
    )
}

pub fn audio_device_switched(ar: bool, name: &str) -> String {
    msg(
        ar,
        format!("Switched audio device to {name}."),
        format!("تم تبديل جهاز الصوت إلى {name}."),
    )
}


pub fn spoke_text(ar: bool) -> String {
    msg(
        ar,
        "Spoke the requested text aloud.".to_string(),
        "تم نطق النص المطلوب.".to_string(),
    )
}

pub fn played_sound(ar: bool, path: &str) -> String {
    msg(
        ar,
        format!("Played audio file {path}."),
        format!("تم تشغيل الملف الصوتي {path}."),
    )
}

pub fn screenshot_saved(ar: bool, dest: &str) -> String {
    if dest == "clipboard" {
        msg(
            ar,
            "Captured screenshot to clipboard.".to_string(),
            "تم التقاط لقطة الشاشة وحفظها في الحافظة.".to_string(),
        )
    } else {
        msg(
            ar,
            format!("Saved screenshot to {dest}."),
            format!("تم حفظ لقطة الشاشة في {dest}."),
        )
    }
}

pub fn events_listed(ar: bool, events: &[CalendarEventInfo]) -> String {
    if events.is_empty() {
        return msg(
            ar,
            "No upcoming events found.".to_string(),
            "لا توجد مواعيد مطابقة.".to_string(),
        );
    }
    let summary = events
        .iter()
        .take(10)
        .map(|e| format!("{} ({})", e.title, e.calendar))
        .collect::<Vec<_>>()
        .join(", ");
    msg(
        ar,
        format!("Found {} events: {summary}.", events.len()),
        format!("تم العثور على {} مواعيد: {summary}.", events.len()),
    )
}

pub fn event_created(ar: bool, ev: &CalendarEventInfo) -> String {
    msg(
        ar,
        format!("Created event '{}' in {}.", ev.title, ev.calendar),
        format!("تم إنشاء الموعد '{}' في تقويم {}.", ev.title, ev.calendar),
    )
}

pub fn reminders_listed(ar: bool, items: &[ReminderInfo]) -> String {
    if items.is_empty() {
        return msg(
            ar,
            "No reminders found.".to_string(),
            "لا توجد تذكيرات مطابقة.".to_string(),
        );
    }
    let summary = items
        .iter()
        .take(10)
        .map(|r| r.title.clone())
        .collect::<Vec<_>>()
        .join(", ");
    msg(
        ar,
        format!("Found {} reminders: {summary}.", items.len()),
        format!("تم العثور على {} تذكيرات: {summary}.", items.len()),
    )
}

pub fn reminder_created(ar: bool, item: &ReminderInfo) -> String {
    msg(
        ar,
        format!("Created reminder '{}' in {}.", item.title, item.list_name),
        format!("تم إنشاء التذكير '{}' في قائمة {}.", item.title, item.list_name),
    )
}


pub fn notes_listed(ar: bool, notes: &[NoteSummary]) -> String {
    if notes.is_empty() {
        return msg(
            ar,
            "No notes found.".to_string(),
            "لم يتم العثور على ملاحظات.".to_string(),
        );
    }
    let titles = notes
        .iter()
        .take(10)
        .map(|n| n.title.clone())
        .collect::<Vec<_>>()
        .join(", ");
    msg(
        ar,
        format!("Found {} notes: {titles}.", notes.len()),
        format!("تم العثور على {} ملاحظات: {titles}.", notes.len()),
    )
}

pub fn note_read(ar: bool, note: &NoteContent) -> String {
    let preview: String = note.body.chars().take(240).collect();
    msg(
        ar,
        format!("Note '{}': {preview}", note.title),
        format!("الملاحظة '{}': {preview}", note.title),
    )
}

pub fn contacts_listed(ar: bool, contacts: &[ContactInfo]) -> String {
    if contacts.is_empty() {
        return msg(
            ar,
            "No matching contacts found.".to_string(),
            "لم يتم العثور على جهات اتصال مطابقة.".to_string(),
        );
    }
    let summary = contacts
        .iter()
        .take(8)
        .map(|c| {
            let detail = c
                .phones
                .first()
                .or_else(|| c.emails.first())
                .map(String::as_str)
                .unwrap_or("");
            if detail.is_empty() {
                c.full_name.clone()
            } else {
                format!("{} ({detail})", c.full_name)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    msg(
        ar,
        format!("Found {} contacts: {summary}.", contacts.len()),
        format!("تم العثور على {} جهات اتصال: {summary}.", contacts.len()),
    )
}

pub fn emails_listed(ar: bool, emails: &[EmailSummary]) -> String {
    if emails.is_empty() {
        return msg(
            ar,
            "No matching emails found.".to_string(),
            "لا توجد رسائل بريد إلكتروني مطابقة.".to_string(),
        );
    }
    let summary = emails
        .iter()
        .take(8)
        .map(|e| format!("{}: {}", e.sender, e.subject))
        .collect::<Vec<_>>()
        .join("; ");
    msg(
        ar,
        format!("Found {} emails: {summary}.", emails.len()),
        format!("تم العثور على {} رسائل بريد: {summary}.", emails.len()),
    )
}

pub fn call_placed(ar: bool, recipient: &str, kind: CallKind) -> String {
    match kind {
        CallKind::Phone => msg(
            ar,
            format!("Calling {recipient}."),
            format!("جاري الاتصال بـ {recipient}."),
        ),
        CallKind::FaceTimeVideo => msg(
            ar,
            format!("Starting FaceTime video call with {recipient}."),
            format!("جاري بدء مكالمة فيديو مع {recipient}."),
        ),
        CallKind::FaceTimeAudio => msg(
            ar,
            format!("Starting FaceTime audio call with {recipient}."),
            format!("جاري بدء مكالمة صوتية مع {recipient}."),
        ),
    }
}

pub fn opened_url(ar: bool, url: &str) -> String {
    msg(ar, format!("Opened {url}."), format!("تم فتح الرابط {url}."))
}

pub fn searched_web(ar: bool, query: &str) -> String {
    msg(
        ar,
        format!("Searched the web for {query}."),
        format!("تم البحث على الويب عن {query}."),
    )
}

pub fn active_tab(ar: bool, tab: &ActiveTabInfo) -> String {
    if tab.title.is_empty() {
        msg(
            ar,
            format!("Active tab in {}: {}.", tab.browser, tab.url),
            format!("علامة التبويب النشطة في {}: {}.", tab.browser, tab.url),
        )
    } else {
        msg(
            ar,
            format!("Active tab in {}: '{}' ({}).", tab.browser, tab.title, tab.url),
            format!("علامة التبويب النشطة في {}: '{}' ({}).", tab.browser, tab.title, tab.url),
        )
    }
}

pub fn page_text(ar: bool, browser: &str, text: &str) -> String {
    if text.trim().is_empty() {
        msg(
            ar,
            format!("No readable text found on the active {browser} tab."),
            format!("لم يتم العثور على نص قابل للقراءة في علامة تبويب {browser} النشطة."),
        )
    } else {
        msg(
            ar,
            format!("Page text from {browser}: {text}"),
            format!("نص الصفحة من {browser}: {text}"),
        )
    }
}

pub fn added_to_reading_list(ar: bool, url: &str) -> String {
    msg(
        ar,
        format!("Added {url} to Safari Reading List."),
        format!("تمت إضافة {url} إلى قائمة القراءة في Safari."),
    )
}

pub fn ran_javascript(ar: bool, browser: &str, result: &str) -> String {
    if result.trim().is_empty() {
        msg(
            ar,
            format!("Executed JavaScript in {browser}."),
            format!("تم تنفيذ JavaScript في {browser}."),
        )
    } else {
        msg(
            ar,
            format!("JavaScript result from {browser}: {result}"),
            format!("نتيجة JavaScript من {browser}: {result}"),
        )
    }
}

pub fn shortcuts_listed(ar: bool, items: &[String]) -> String {
    if items.is_empty() {
        return msg(
            ar,
            "No shortcuts are installed.".to_string(),
            "لا توجد اختصارات مثبّتة.".to_string(),
        );
    }
    let preview = items.iter().take(20).cloned().collect::<Vec<_>>().join(", ");
    msg(
        ar,
        format!("Available shortcuts ({}): {preview}.", items.len()),
        format!("الاختصارات المتاحة ({}): {preview}.", items.len()),
    )
}

pub fn shortcut_ran(ar: bool, name: &str, output: &str) -> String {
    if output.trim().is_empty() {
        msg(
            ar,
            format!("Ran shortcut '{name}'."),
            format!("تم تشغيل الاختصار '{name}'."),
        )
    } else {
        msg(
            ar,
            format!("Ran shortcut '{name}': {output}"),
            format!("تم تشغيل الاختصار '{name}': {output}"),
        )
    }
}

pub fn terminal_command_ran(ar: bool, app: &str, command: &str) -> String {
    msg(
        ar,
        format!("Ran command in {app}: {command}"),
        format!("تم تشغيل الأمر في {app}: {command}"),
    )
}

pub fn screen_sharing_opened(ar: bool, host: &str) -> String {
    msg(
        ar,
        format!("Opened Screen Sharing to {host}."),
        format!("تم فتح مشاركة الشاشة إلى {host}."),
    )
}

pub fn native_prompt_result(ar: bool, result: &str) -> String {
    if result.trim().is_empty() {
        msg(
            ar,
            "Displayed native prompt.".to_string(),
            "تم عرض النافذة الحوارية.".to_string(),
        )
    } else {
        msg(
            ar,
            format!("Prompt response: {result}."),
            format!("استجابة النافذة الحوارية: {result}."),
        )
    }
}

pub fn clock_op_result(ar: bool, op: ClockOp, outcome: &ClockOutcome) -> String {
    match op {
        ClockOp::SetTimer => clock_result(ar, true, outcome),
        ClockOp::CreateAlarm => clock_result(ar, false, outcome),
        ClockOp::PauseTimer => msg(ar, "Paused timer.".to_string(), "تم إيقاف المؤقت مؤقتًا.".to_string()),
        ClockOp::ResumeTimer => msg(ar, "Resumed timer.".to_string(), "تم استئناف المؤقت.".to_string()),
        ClockOp::CancelTimer => msg(ar, "Cancelled timer.".to_string(), "تم إلغاء المؤقت.".to_string()),
        ClockOp::UpdateAlarm => msg(
            ar,
            format!("Updated alarm ({}).", outcome.target),
            format!("تم تحديث المنبه ({}).", outcome.target),
        ),
        ClockOp::DeleteAlarm => msg(
            ar,
            format!("Deleted alarm ({}).", outcome.target),
            format!("تم حذف المنبه ({}).", outcome.target),
        ),
        ClockOp::SnoozeAlarm => msg(ar, "Snoozed alarm.".to_string(), "تم تأجيل المنبه.".to_string()),
        ClockOp::DismissAlarm => msg(ar, "Dismissed alarm.".to_string(), "تم إيقاف المنبه.".to_string()),
        ClockOp::StartStopwatch => msg(ar, "Started stopwatch.".to_string(), "تم بدء ساعة الإيقاف.".to_string()),
        ClockOp::StopStopwatch => msg(ar, "Stopped stopwatch.".to_string(), "تم إيقاف ساعة الإيقاف.".to_string()),
        ClockOp::LapStopwatch => msg(ar, "Recorded stopwatch lap.".to_string(), "تم تسجيل جولة في ساعة الإيقاف.".to_string()),
        ClockOp::ResetStopwatch => msg(ar, "Reset stopwatch.".to_string(), "تمت إعادة ضبط ساعة الإيقاف.".to_string()),
    }
}

pub fn definition_result(ar: bool, res: &DefinitionResult) -> String {
    if let Some(def) = res.definition.as_deref().filter(|s| !s.is_empty()) {
        msg(
            ar,
            format!("Definition of '{}': {def}", res.word),
            format!("تعريف '{}': {def}", res.word),
        )
    } else {
        msg(
            ar,
            format!("Opened Dictionary app for '{}'.", res.word),
            format!("تم فتح تطبيق القاموس لكلمة '{}'.", res.word),
        )
    }
}

pub fn maps_opened(ar: bool, target: &str, is_directions: bool) -> String {
    if is_directions {
        msg(
            ar,
            format!("Opened Maps directions to {target}."),
            format!("تم فتح الاتجاهات في الخرائط إلى {target}."),
        )
    } else {
        msg(
            ar,
            format!("Opened Maps for {target}."),
            format!("تم فتح الخرائط للبحث عن {target}."),
        )
    }
}

pub fn weather_result(ar: bool, output: &str, location: Option<&str>) -> String {
    if !output.trim().is_empty() {
        return msg(ar, output.to_string(), format!("حالة الطقس: {output}"));
    }
    match location.filter(|s| !s.trim().is_empty()) {
        Some(loc) => msg(
            ar,
            format!("Opened Weather for {loc}."),
            format!("تم فتح تطبيق الطقس لموقع {loc}."),
        ),
        None => msg(
            ar,
            "Opened Weather app.".to_string(),
            "تم فتح تطبيق الطقس.".to_string(),
        ),
    }
}

pub fn find_my_opened(ar: bool, target: FindMyTarget) -> String {
    msg(
        ar,
        format!("Opened Find My ({}).", target.label()),
        format!("تم فتح تطبيق تحديد الموقع ({}).", target.label()),
    )
}

pub fn podcasts_opened(ar: bool) -> String {
    msg(
        ar,
        "Opened Apple Podcasts.".to_string(),
        "تم فتح تطبيق Apple Podcasts.".to_string(),
    )
}

pub fn photos_listed(ar: bool, items: &[PhotoItem]) -> String {
    if items.is_empty() {
        return msg(
            ar,
            "No matching photos found.".to_string(),
            "لم يتم العثور على صور مطابقة.".to_string(),
        );
    }
    let preview = items
        .iter()
        .take(10)
        .map(|p| {
            if p.name.is_empty() {
                p.filename.clone()
            } else {
                p.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    msg(
        ar,
        format!("Found {} photos: {preview}.", items.len()),
        format!("تم العثور على {} صور: {preview}.", items.len()),
    )
}

pub fn slideshow_started(ar: bool, target: &str) -> String {
    msg(
        ar,
        format!("Started Photos slideshow for '{target}'."),
        format!("تم بدء عرض الشرائح في الصور لـ '{target}'."),
    )
}

pub fn photos_exported(ar: bool, summary: &str) -> String {
    msg(
        ar,
        format!("Exported photos: {summary}."),
        format!("تم تصدير الصور: {summary}."),
    )
}

pub fn photo_container_deleted(ar: bool, kind: &str, name: &str) -> String {
    msg(
        ar,
        format!("Deleted Photos {kind} '{name}'."),
        format!("تم حذف {kind} '{name}' من تطبيق الصور."),
    )
}

pub fn shortcut_action_done(ar: bool, en_label: String, ar_label: String, output: &str) -> String {
    if output.trim().is_empty() {
        msg(ar, en_label, ar_label)
    } else {
        msg(ar, format!("{en_label} ({output})"), format!("{ar_label} ({output})"))
    }
}
