pub mod audio;
pub mod host;
mod hud;
pub mod ipc;
pub mod keychain;
pub mod os_tools;
pub mod safety;
pub mod sidecar;
mod tray;

use crate::host::UltronHost;
use crate::hud::TauriHudHost;
use crate::ipc::{TungsteniteIpcTransport, UiStateUpdate};
use crate::sidecar::{PythonSidecarLauncher, SidecarManager, SystemClock};
use crate::tray::setup_tray;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Manager, RunEvent};

struct SharedHostState {
    host: Arc<UltronHost>,
}

#[tauri::command]
fn get_hud_state(state: tauri::State<'_, SharedHostState>) -> UiStateUpdate {
    state.host.current_state()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let launcher =
        Arc::new(PythonSidecarLauncher::discover().expect("Python sidecar must be available"));
    let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));

    let builder = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_hud_state])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let hud = Arc::new(TauriHudHost::new(app.handle().clone()));
            let host = Arc::new(UltronHost::with_standby_linger(
                sidecar,
                Arc::new(TungsteniteIpcTransport),
                hud,
                Duration::from_secs(3),
            ));

            app.manage(SharedHostState { host: host.clone() });
            setup_tray(app, host.clone())?;

            let host_for_ttl = host;
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(5));
                loop {
                    interval.tick().await;
                    let _ = host_for_ttl.tick_idle_ttl();
                }
            });

            Ok(())
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |app_handle, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() {
                // `code.is_none()` fires when the last window (the HUD WKWebView) is destroyed;
                // explicit `app.exit(0)` passes `Some(0)` and OS quit triggers `RunEvent::Exit`.
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            if let Some(state) = app_handle.try_state::<SharedHostState>() {
                let _ = state.host.shutdown();
            }
        }
        _ => {}
    });
}
