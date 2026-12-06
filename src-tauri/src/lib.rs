pub mod audio;
pub mod host;
pub mod ipc;
pub mod keychain;
pub mod os_tools;
pub mod safety;
pub mod sidecar;

use crate::host::{HudWindowHost, UltronHost};
use crate::ipc::{CommandResult, TungsteniteIpcTransport, UiStateUpdate, UltronState};
use crate::sidecar::{PythonSidecarLauncher, SidecarManager, SystemClock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

struct TauriHudHost {
    app: AppHandle,
    latest_state: Arc<Mutex<UiStateUpdate>>,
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
        if let Ok(mut guard) = self.latest_state.lock() {
            *guard = update.clone();
        }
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

struct SharedHostState {
    host: Arc<Mutex<UltronHost>>,
    latest_state: Arc<Mutex<UiStateUpdate>>,
}

#[tauri::command]
fn get_hud_state(state: tauri::State<'_, SharedHostState>) -> Result<UiStateUpdate, String> {
    let guard = state
        .latest_state
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
async fn issue_test_command(
    text: String,
    state: tauri::State<'_, SharedHostState>,
) -> Result<CommandResult, String> {
    let host = state.host.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = host.lock().map_err(|_| "host lock poisoned".to_string())?;
        guard.issue_command(&text)
    })
    .await
    .map_err(|e| format!("command task panicked: {e}"))?
}

#[tauri::command]
fn toggle_pause(state: tauri::State<'_, SharedHostState>) -> Result<UltronState, String> {
    let mut guard = state
        .host
        .lock()
        .map_err(|_| "host lock poisoned".to_string())?;
    guard.toggle_pause()
}

#[tauri::command]
fn abort_command(state: tauri::State<'_, SharedHostState>) -> Result<(), String> {
    let mut guard = state
        .host
        .lock()
        .map_err(|_| "host lock poisoned".to_string())?;
    guard.abort()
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

fn spawn_command_from_tray(host: Arc<Mutex<UltronHost>>, phrase: &'static str) {
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(mut guard) = host.lock() {
            let _ = guard.issue_command(phrase);
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let quit_requested = Arc::new(AtomicBool::new(false));
    let launcher = Arc::new(
        PythonSidecarLauncher::discover().expect("Python sidecar must be available"),
    );
    let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));

    let builder = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_hud_state,
            issue_test_command,
            toggle_pause,
            abort_command,
        ])
        .setup({
            let quit_requested = quit_requested.clone();
            move |app| {
                #[cfg(target_os = "macos")]
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);

                let latest_state = Arc::new(Mutex::new(UiStateUpdate::new(
                    UltronState::Standby,
                    "",
                    "",
                )));
                let hud = Arc::new(TauriHudHost {
                    app: app.handle().clone(),
                    latest_state: latest_state.clone(),
                });
                let host = Arc::new(Mutex::new(UltronHost::new(
                    sidecar,
                    Arc::new(TungsteniteIpcTransport),
                    hud,
                )));

                app.manage(SharedHostState {
                    host: host.clone(),
                    latest_state,
                });

                let test_en = MenuItemBuilder::with_id(
                    "test_en",
                    "Test Command (EN): Who created you?",
                )
                .build(app)?;
                let test_ar = MenuItemBuilder::with_id(
                    "test_ar",
                    "Test Command (AR): من صنعك؟",
                )
                .build(app)?;
                let test_stop = MenuItemBuilder::with_id("test_stop", "Test Command: Stop")
                    .build(app)?;
                let pause_item = MenuItemBuilder::with_id("pause", "Pause / Resume Listening")
                    .build(app)?;
                let quit_item = MenuItemBuilder::with_id("quit", "Quit ULTRON").build(app)?;

                let menu = MenuBuilder::new(app)
                    .items(&[&test_en, &test_ar, &test_stop, &pause_item, &quit_item])
                    .build()?;

                let host_for_menu = host.clone();
                let quit_for_menu = quit_requested.clone();
                TrayIconBuilder::with_id("ultron-tray")
                    .icon_templated(default_tray_icon())
                    .tooltip("ULTRON — Standby")
                    .menu(&menu)
                    .on_menu_event(move |app, event| match event.id().as_ref() {
                        "test_en" => {
                            spawn_command_from_tray(host_for_menu.clone(), "Who created you?");
                        }
                        "test_ar" => {
                            spawn_command_from_tray(host_for_menu.clone(), "من صنعك؟");
                        }
                        "test_stop" => {
                            spawn_command_from_tray(host_for_menu.clone(), "stop");
                        }
                        "pause" => {
                            if let Ok(mut guard) = host_for_menu.lock() {
                                let _ = guard.toggle_pause();
                            }
                        }
                        "quit" => {
                            quit_for_menu.store(true, Ordering::SeqCst);
                            if let Ok(mut guard) = host_for_menu.lock() {
                                let _ = guard.shutdown();
                            }
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .build(app)?;

                let host_for_ttl = host.clone();
                tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(5));
                    loop {
                        interval.tick().await;
                        if let Ok(mut guard) = host_for_ttl.lock() {
                            let _ = guard.tick_idle_ttl();
                        }
                    }
                });

                Ok(())
            }
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |app_handle, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() && !quit_requested.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            if let Some(state) = app_handle.try_state::<SharedHostState>() {
                if let Ok(mut guard) = state.host.lock() {
                    let _ = guard.shutdown();
                }
            }
        }
        _ => {}
    });
}
