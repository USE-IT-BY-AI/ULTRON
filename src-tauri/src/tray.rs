use crate::host::UltronHost;
use crate::ipc::UltronState;
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WebviewWindowBuilder};

struct TrayPauseItem(MenuItem<tauri::Wry>);

fn tray_labels(state: UltronState) -> (&'static str, &'static str) {
    let tooltip = match state {
        UltronState::Standby => "ULTRON — Standby",
        UltronState::Listening => "ULTRON — Listening",
        UltronState::Thinking => "ULTRON — Thinking",
        UltronState::Acting => "ULTRON — Acting",
        UltronState::Confirming => "ULTRON — Awaiting Confirmation",
        UltronState::Paused => "ULTRON — Paused",
    };
    let pause_text = if state == UltronState::Paused {
        "Resume Listening"
    } else {
        "Pause Listening"
    };
    (tooltip, pause_text)
}

pub(crate) fn tray_menu_item_ids(state: UltronState) -> Vec<(&'static str, &'static str)> {
    let (_, pause_text) = tray_labels(state);
    vec![
        ("audit_log", "View Audit Log"),
        ("check_updates", "Check for Updates…"),
        ("settings", "Settings…"),
        ("pause", pause_text),
        ("quit", "Quit ULTRON"),
    ]
}

pub fn update_tray_tooltip(app: &AppHandle, state: UltronState) {
    let (tooltip, pause_text) = tray_labels(state);
    if let Some(tray) = app.tray_by_id("ultron-tray") {
        let _ = tray.set_tooltip(Some(tooltip));
        let icon = tray_icon_for_state(state);
        if state == UltronState::Standby {
            let _ = tray.set_icon_templated(Some(icon));
        } else {
            let _ = tray.set_icon(Some(icon));
        }
    }
    if let Some(pause_item) = app.try_state::<TrayPauseItem>() {
        let _ = pause_item.0.set_text(pause_text);
    }
}

pub(crate) fn tray_icon_rgba_for_state(state: UltronState) -> Vec<u8> {
    let size = 16usize;
    let mut rgba = Vec::with_capacity(size * size * 4);
    let (rgb, show_core, is_paused) = match state {
        UltronState::Standby => ([0u8, 0u8, 0u8], false, false),
        UltronState::Listening => ([16u8, 185u8, 129u8], true, false),
        UltronState::Thinking | UltronState::Acting | UltronState::Confirming => {
            ([245u8, 158u8, 11u8], true, false)
        }
        UltronState::Paused => ([113u8, 113u8, 122u8], false, true),
    };
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - 7.5;
            let dy = y as f32 - 7.5;
            let r2 = dx * dx + dy * dy;
            let in_outer_ring = (16.0..=42.0).contains(&r2);
            let in_inner_dot = show_core && r2 <= 6.25;
            let in_pause_bars = is_paused
                && (4..=11).contains(&y)
                && ((5..=6).contains(&x) || (9..=10).contains(&x));
            if in_outer_ring || in_inner_dot || in_pause_bars {
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    rgba
}

fn tray_icon_for_state(state: UltronState) -> Image<'static> {
    Image::new_owned(tray_icon_rgba_for_state(state), 16, 16)
}

fn open_window_from_config(
    app: &AppHandle,
    label: &str,
    focus_section: Option<&str>,
) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(label) {
        window.show()?;
        window.set_focus()?;
        if let Some(section) = focus_section {
            let _ = window.emit("settings:navigate", section);
        }
        return Ok(());
    }

    let window_config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == label)
        .ok_or_else(|| tauri::Error::WindowNotFound)?;

    let mut builder = WebviewWindowBuilder::from_config(app, window_config)?.visible(true);
    if let Some(section) = focus_section {
        let escaped = serde_json::to_string(section).unwrap_or_else(|_| "\"\"".to_string());
        builder = builder.initialization_script(format!(
            "window.__ULTRON_INITIAL_SETTINGS_SECTION__ = {escaped};"
        ));
    }
    let window = builder.build()?;
    let _ = window.set_focus();
    if let Some(section) = focus_section {
        let _ = window.emit("settings:navigate", section);
    }
    Ok(())
}

fn open_settings_window(app: &AppHandle, focus_section: Option<&str>) -> tauri::Result<()> {
    open_window_from_config(app, "settings", focus_section)
}

pub(crate) fn open_onboarding_window(app: &AppHandle) -> tauri::Result<()> {
    open_window_from_config(app, "onboarding", None)
}

pub fn setup_tray(app: &tauri::App, host: Arc<UltronHost>) -> tauri::Result<()> {
    let initial_state = host.current_state().state;
    let (initial_tooltip, _) = tray_labels(initial_state);

    let item_specs = tray_menu_item_ids(initial_state);
    let mut built_items = Vec::with_capacity(item_specs.len());
    for (id, label) in item_specs {
        let item = MenuItemBuilder::with_id(id, label).build(app)?;
        if id == "pause" {
            app.manage(TrayPauseItem(item.clone()));
        }
        built_items.push(item);
    }

    let mut menu_builder = MenuBuilder::new(app);
    for item in &built_items {
        menu_builder = menu_builder.item(item);
    }
    let menu = menu_builder.build()?;

    let mut builder = TrayIconBuilder::with_id("ultron-tray");
    if initial_state == UltronState::Standby {
        builder = builder.icon_templated(tray_icon_for_state(initial_state));
    } else {
        builder = builder.icon(tray_icon_for_state(initial_state));
    }
    builder
        .tooltip(initial_tooltip)
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "audit_log" => {
                let _ = open_settings_window(app, Some("audit-log"));
            }
            "check_updates" => {
                let _ = open_settings_window(app, Some("updates"));
            }
            "settings" => {
                let _ = open_settings_window(app, None);
            }
            "pause" => {
                let pause_host = host.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = pause_host.toggle_pause();
                });
            }
            "quit" => {
                let _ = host.shutdown();
                app.exit(0);
            }
            _ => {}
        })
        .build(app)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_omits_debug_items_and_includes_view_audit_log() {
        let items = tray_menu_item_ids(UltronState::Standby);
        let ids: Vec<&str> = items.iter().map(|(id, _)| *id).collect();
        assert!(!ids.iter().any(|id| id.starts_with("test_")));
        assert_eq!(
            ids,
            vec!["audit_log", "check_updates", "settings", "pause", "quit"]
        );
        assert_eq!(items[0].1, "View Audit Log");
        assert_eq!(items[1].1, "Check for Updates…");
        assert_eq!(items[3].1, "Pause Listening");

        let paused_items = tray_menu_item_ids(UltronState::Paused);
        assert_eq!(paused_items[3].1, "Resume Listening");
    }

    #[test]
    fn tray_icons_differ_across_ultron_states() {
        let standby = tray_icon_rgba_for_state(UltronState::Standby);
        let listening = tray_icon_rgba_for_state(UltronState::Listening);
        let thinking = tray_icon_rgba_for_state(UltronState::Thinking);
        let acting = tray_icon_rgba_for_state(UltronState::Acting);
        let confirming = tray_icon_rgba_for_state(UltronState::Confirming);
        let paused = tray_icon_rgba_for_state(UltronState::Paused);

        for buf in [&standby, &listening, &thinking, &paused] {
            assert_eq!(buf.len(), 16 * 16 * 4);
            assert!(buf.iter().skip(3).step_by(4).any(|&a| a > 0));
        }

        assert_ne!(standby, listening);
        assert_ne!(listening, thinking);
        assert_ne!(thinking, paused);
        assert_ne!(standby, paused);
        assert_eq!(thinking, acting);
        assert_eq!(acting, confirming);
    }
}
