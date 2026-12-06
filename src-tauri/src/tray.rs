use crate::host::{HudWindowHost, UltronHost};
use crate::ipc::{UiStateUpdate, UltronState};
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub struct TauriHudHost {
    app: AppHandle,
}

impl TauriHudHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl HudWindowHost for TauriHudHost {
    fn ensure_hud_created(&self) -> Result<(), String> {
        if self.app.get_webview_window("hud").is_none() {
            WebviewWindowBuilder::new(&self.app, "hud", WebviewUrl::App("index.html".into()))
                .title("ULTRON HUD")
                .inner_size(520.0, 120.0)
                .decorations(false)
                .transparent(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .center()
                .visible(true)
                .build()
                .map_err(|e| format!("failed to build HUD WKWebView: {e}"))?;
        }
        Ok(())
    }

    fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String> {
        if let Some(tray) = self.app.tray_by_id("ultron-tray") {
            let label = match update.state {
                UltronState::Standby => "ULTRON — Standby",
                UltronState::Listening => "ULTRON — Listening",
                UltronState::Thinking => "ULTRON — Thinking",
                UltronState::Acting => "ULTRON — Acting",
                UltronState::Paused => "ULTRON — Paused",
            };
            let _ = tray.set_tooltip(Some(label));
        }
        self.app
            .emit("ui:state_update", update)
            .map_err(|e| format!("failed to emit ui:state_update: {e}"))
    }

    fn destroy_hud(&self) -> Result<(), String> {
        if let Some(window) = self.app.get_webview_window("hud") {
            window
                .destroy()
                .map_err(|e| format!("failed to destroy HUD WKWebView: {e}"))?;
        }
        Ok(())
    }

    fn is_hud_active(&self) -> bool {
        self.app.get_webview_window("hud").is_some()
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

pub fn setup_tray(app: &tauri::App, host: Arc<UltronHost>) -> tauri::Result<()> {
    let test_en =
        MenuItemBuilder::with_id("test_en", "Test Command (EN): Who created you?").build(app)?;
    let test_ar = MenuItemBuilder::with_id("test_ar", "Test Command (AR): من صنعك؟").build(app)?;
    let test_stop = MenuItemBuilder::with_id("test_stop", "Test Command: Stop").build(app)?;
    let pause_item =
        MenuItemBuilder::with_id("pause", "Pause / Resume Listening").build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "Quit ULTRON").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[&test_en, &test_ar, &test_stop, &pause_item, &quit_item])
        .build()?;

    TrayIconBuilder::with_id("ultron-tray")
        .icon_templated(default_tray_icon())
        .tooltip("ULTRON — Standby")
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "test_en" => spawn_command_from_tray(host.clone(), "Who created you?"),
            "test_ar" => spawn_command_from_tray(host.clone(), "من صنعك؟"),
            "test_stop" => spawn_command_from_tray(host.clone(), "stop"),
            "pause" => {
                let _ = host.toggle_pause();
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
