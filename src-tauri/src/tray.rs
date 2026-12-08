use crate::host::UltronHost;
use crate::ipc::UltronState;
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WebviewWindowBuilder};

struct TrayPauseItem(MenuItem<tauri::Wry>);

pub fn update_tray_tooltip(app: &AppHandle, state: UltronState) {
    if let Some(tray) = app.tray_by_id("ultron-tray") {
        let label = match state {
            UltronState::Standby => "ULTRON — Standby",
            UltronState::Listening => "ULTRON — Listening",
            UltronState::Thinking => "ULTRON — Thinking",
            UltronState::Acting => "ULTRON — Acting",
            UltronState::Paused => "ULTRON — Paused",
        };
        let _ = tray.set_tooltip(Some(label));
    }
    if let Some(pause_item) = app.try_state::<TrayPauseItem>() {
        let text = if state == UltronState::Paused {
            "Resume Listening"
        } else {
            "Pause Listening"
        };
        let _ = pause_item.0.set_text(text);
    }
}

fn default_tray_icon() -> Image<'static> {
    let size = 16usize;
    let mut rgba = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - 7.5;
            let dy = y as f32 - 7.5;
            let r2 = dx * dx + dy * dy;
            if (16.0..=42.0).contains(&r2) {
                rgba.extend_from_slice(&[0, 0, 0, 255]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    Image::new_owned(rgba, size as u32, size as u32)
}

fn spawn_command_from_tray(host: Arc<UltronHost>, phrase: &'static str) {
    tauri::async_runtime::spawn_blocking(move || {
        let _ = host.issue_command(phrase);
    });
}

fn open_settings_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("settings") {
        window.show()?;
        window.set_focus()?;
        return Ok(());
    }

    let settings_config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "settings")
        .ok_or_else(|| tauri::Error::WindowNotFound)?;

    WebviewWindowBuilder::from_config(app, settings_config)?
        .visible(true)
        .build()?;
    Ok(())
}

pub fn setup_tray(app: &tauri::App, host: Arc<UltronHost>) -> tauri::Result<()> {
    let initial_state = host.current_state().state;
    let initial_pause_text = if initial_state == UltronState::Paused {
        "Resume Listening"
    } else {
        "Pause Listening"
    };
    let initial_tooltip = if initial_state == UltronState::Paused {
        "ULTRON — Paused"
    } else {
        "ULTRON — Standby"
    };

    let test_en =
        MenuItemBuilder::with_id("test_en", "Test Command (EN): Who created you?").build(app)?;
    let test_ar = MenuItemBuilder::with_id("test_ar", "Test Command (AR): من صنعك؟").build(app)?;
    let test_stop = MenuItemBuilder::with_id("test_stop", "Test Command: Stop").build(app)?;
    let settings_item = MenuItemBuilder::with_id("settings", "Settings…").build(app)?;
    let pause_item = MenuItemBuilder::with_id("pause", initial_pause_text).build(app)?;
    app.manage(TrayPauseItem(pause_item.clone()));
    let quit_item = MenuItemBuilder::with_id("quit", "Quit ULTRON").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &test_en,
            &test_ar,
            &test_stop,
            &settings_item,
            &pause_item,
            &quit_item,
        ])
        .build()?;

    TrayIconBuilder::with_id("ultron-tray")
        .icon_templated(default_tray_icon())
        .tooltip(initial_tooltip)
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "test_en" => spawn_command_from_tray(host.clone(), "Who created you?"),
            "test_ar" => spawn_command_from_tray(host.clone(), "من صنعك؟"),
            "test_stop" => spawn_command_from_tray(host.clone(), "stop"),
            "settings" => {
                let _ = open_settings_window(app);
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
