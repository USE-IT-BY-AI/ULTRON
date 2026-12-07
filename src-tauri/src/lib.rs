pub mod audio;
pub mod host;
mod hud;
pub mod ipc;
pub mod keychain;
pub mod os_tools;
pub mod safety;
pub mod settings;
pub mod sidecar;
mod tray;
pub mod voice;

use crate::audio::MacOsAudioOutputAdapter;
use crate::host::UltronHost;
use crate::hud::TauriHudHost;
use crate::ipc::{TungsteniteIpcTransport, UiStateUpdate};
use crate::keychain::{KeychainStore, MacOsKeychainAdapter};
use crate::settings::{
    ApiKeyProvider, ByokSettingsManager, ByokSettingsSnapshot, LlmSlotConfig, SttConfig, TtsConfig,
};
use crate::sidecar::{PythonSidecarLauncher, SidecarManager, SystemClock};
use crate::tray::setup_tray;
use crate::voice::VoicePipeline;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Manager, RunEvent};

struct SharedHostState {
    host: Arc<UltronHost>,
    settings: Arc<ByokSettingsManager>,
    voice: Mutex<Option<VoicePipeline>>,
}

#[tauri::command]
fn get_hud_state(state: tauri::State<'_, SharedHostState>) -> UiStateUpdate {
    state.host.current_state()
}

#[tauri::command]
fn get_byok_settings(
    state: tauri::State<'_, SharedHostState>,
) -> Result<ByokSettingsSnapshot, String> {
    state.settings.get_snapshot().map_err(String::from)
}

fn finalize_settings_update(
    state: &tauri::State<'_, SharedHostState>,
    result: Result<ByokSettingsSnapshot, crate::settings::SettingsError>,
) -> Result<ByokSettingsSnapshot, String> {
    let snapshot = result.map_err(String::from)?;
    // Persisted settings/keychain updates succeed independently of warm sidecar sync;
    // any failed live push clears the IPC session so the next Command syncs cleanly.
    let _ = state.host.sync_settings_if_connected();
    Ok(snapshot)
}

#[tauri::command]
fn update_byok_slots(
    state: tauri::State<'_, SharedHostState>,
    fast_router: LlmSlotConfig,
    vision_computer_use: LlmSlotConfig,
) -> Result<ByokSettingsSnapshot, String> {
    finalize_settings_update(
        &state,
        state.settings.update_slots(fast_router, vision_computer_use),
    )
}

#[tauri::command]
fn update_speech_settings(
    state: tauri::State<'_, SharedHostState>,
    stt: SttConfig,
    tts: TtsConfig,
) -> Result<ByokSettingsSnapshot, String> {
    finalize_settings_update(&state, state.settings.update_speech(stt, tts))
}

#[tauri::command]
fn set_provider_api_key(
    state: tauri::State<'_, SharedHostState>,
    provider: ApiKeyProvider,
    api_key: String,
) -> Result<ByokSettingsSnapshot, String> {
    finalize_settings_update(&state, state.settings.set_provider_api_key(provider, &api_key))
}

#[tauri::command]
fn remove_provider_api_key(
    state: tauri::State<'_, SharedHostState>,
    provider: ApiKeyProvider,
) -> Result<ByokSettingsSnapshot, String> {
    finalize_settings_update(&state, state.settings.remove_provider_api_key(provider))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let launcher = Arc::new(PythonSidecarLauncher::lazy());
    let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));

    let builder = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_hud_state,
            get_byok_settings,
            update_byok_slots,
            update_speech_settings,
            set_provider_api_key,
            remove_provider_api_key
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let config_dir = app.path().app_config_dir().map_err(Box::new)?;
            let settings = Arc::new(
                ByokSettingsManager::load_or_default(
                    config_dir.join("byok_settings.json"),
                    KeychainStore::new(Arc::new(MacOsKeychainAdapter)),
                )
                .map_err(Box::new)?,
            );

            let hud = Arc::new(TauriHudHost::new(app.handle().clone()));
            let host = Arc::new(
                UltronHost::with_standby_linger(
                    sidecar,
                    Arc::new(TungsteniteIpcTransport),
                    hud,
                    Duration::from_secs(3),
                )
                .with_settings(settings.clone())
                .with_audio_output(Arc::new(MacOsAudioOutputAdapter::new())),
            );

            let resource_dir = app.path().resource_dir().ok();
            let voice_pipeline =
                match VoicePipeline::start_system(host.clone(), resource_dir.as_deref()) {
                    Ok(pipeline) => Some(pipeline),
                    Err(err) => {
                        eprintln!("ULTRON voice pipeline unavailable at launch: {err}");
                        None
                    }
                };

            app.manage(SharedHostState {
                host: host.clone(),
                settings,
                voice: Mutex::new(voice_pipeline),
            });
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
                if let Ok(mut voice) = state.voice.lock() {
                    *voice = None;
                }
                let _ = state.host.shutdown();
            }
        }
        _ => {}
    });
}
