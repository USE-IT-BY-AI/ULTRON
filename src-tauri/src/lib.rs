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
use crate::host::{AbortReason, ConfirmationAnnouncer, UltronHost};
use crate::hud::TauriHudHost;
use crate::ipc::{TungsteniteIpcTransport, UiStateUpdate};
use crate::keychain::{KeychainStore, MacOsKeychainAdapter};
use crate::os_tools::executor::NativeOsToolExecutor;
use crate::os_tools::{EnigoSimulatorFactory, MainThreadRunner, OsExecutor};
#[cfg(target_os = "macos")]
use crate::safety::cgevent_tap::MacOsCgEventTapHandle;
use crate::safety::kill_switch::{GlobalHotkeyWatcher, KillSwitchMonitor, KillSwitchSource};
use crate::safety::override_monitor::{
    generate_session_nonce, OverrideDecision, PhysicalInputOverrideMonitor,
};
use crate::safety::PendingConfirmation;
use crate::settings::audit::{
    AuditLogPage, AuditLogQuery, AuditPurgeRequest, AuditPurgeResult, SidecarCliAuditStore,
};
use crate::settings::{
    ApiKeyProvider, ByokSettingsManager, ByokSettingsSnapshot, LlmSlotConfig,
    MemorySettingsSnapshot, SafetySettingsSnapshot, SttConfig, TtsConfig,
};
use crate::sidecar::{PythonSidecarLauncher, SidecarManager, SystemClock};
use crate::tray::setup_tray;
use crate::voice::{VoicePipeline, VoiceprintUiSnapshot};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Manager, RunEvent};

struct TauriMainThreadRunner(tauri::AppHandle);

impl MainThreadRunner for TauriMainThreadRunner {
    fn dispatch(&self, task: Box<dyn FnOnce() + Send + 'static>) -> Result<(), String> {
        self.0
            .run_on_main_thread(task)
            .map_err(|e| format!("main-thread dispatch failed: {e}"))
    }
}

struct SystemVoiceConfirmationAnnouncer;

impl ConfirmationAnnouncer for SystemVoiceConfirmationAnnouncer {
    fn announce(&self, pending: &PendingConfirmation) {
        let has_arabic = pending
            .action_label
            .chars()
            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
        let prompt = if has_arabic {
            format!("تأكيد الإجراء: {}", pending.action_label)
        } else {
            format!("Confirm action: {}", pending.action_label)
        };
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("/usr/bin/say")
                .arg(prompt)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        #[cfg(not(target_os = "macos"))]
        let _ = prompt;
    }
}

struct SafetyRuntimeGuards {
    kill_switch_watcher: Option<Arc<Mutex<GlobalHotkeyWatcher>>>,
    kill_switch_monitor: KillSwitchMonitor,
    #[cfg(target_os = "macos")]
    _cgevent_tap: Option<MacOsCgEventTapHandle>,
}

struct SharedHostState {
    app_handle: tauri::AppHandle,
    host: Arc<UltronHost>,
    settings: Arc<ByokSettingsManager>,
    voice: Mutex<Option<Arc<VoicePipeline>>>,
    safety: Mutex<Option<SafetyRuntimeGuards>>,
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

fn clone_voice_pipeline(state: &SharedHostState) -> Result<Arc<VoicePipeline>, String> {
    let guard = state
        .voice
        .lock()
        .map_err(|_| "voice pipeline lock poisoned".to_string())?;
    guard
        .as_ref()
        .cloned()
        .ok_or_else(|| "voice pipeline is not running".to_string())
}

#[tauri::command]
fn get_voiceprint_status(
    state: tauri::State<'_, SharedHostState>,
) -> Result<VoiceprintUiSnapshot, String> {
    Ok(clone_voice_pipeline(&state)?.voiceprint_status())
}

#[tauri::command]
async fn record_voiceprint_phrase(
    state: tauri::State<'_, SharedHostState>,
) -> Result<VoiceprintUiSnapshot, String> {
    let pipeline = clone_voice_pipeline(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        pipeline
            .record_voiceprint_phrase()
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("voiceprint phrase recording task failed: {err}"))?
}

#[tauri::command]
fn cancel_voiceprint_enrollment(
    state: tauri::State<'_, SharedHostState>,
) -> Result<VoiceprintUiSnapshot, String> {
    clone_voice_pipeline(&state)?
        .cancel_voiceprint_enrollment()
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn skip_voiceprint_enrollment(
    state: tauri::State<'_, SharedHostState>,
) -> Result<VoiceprintUiSnapshot, String> {
    clone_voice_pipeline(&state)?
        .skip_voiceprint_enrollment()
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn get_safety_settings(
    state: tauri::State<'_, SharedHostState>,
) -> Result<SafetySettingsSnapshot, String> {
    state.settings.get_safety_settings().map_err(String::from)
}

#[tauri::command]
fn update_safety_settings(
    state: tauri::State<'_, SharedHostState>,
    safety: SafetySettingsSnapshot,
) -> Result<SafetySettingsSnapshot, String> {
    let previous = state
        .settings
        .get_safety_settings()
        .map_err(String::from)?;
    let normalized = state
        .settings
        .validate_safety_settings(safety)
        .map_err(String::from)?;
    let saved = state
        .settings
        .update_safety_settings(normalized.clone())
        .map_err(String::from)?;

    let apply_runtime = (|| -> Result<(), String> {
        let (watcher_arc, monitor) = {
            let guard = state
                .safety
                .lock()
                .map_err(|_| "safety runtime lock poisoned".to_string())?;
            let runtime = guard
                .as_ref()
                .ok_or_else(|| "safety runtime is not initialized".to_string())?;
            (
                runtime.kill_switch_watcher.clone(),
                runtime.kill_switch_monitor.clone(),
            )
        };

        if let Some(watcher) = watcher_arc {
            let hotkey = saved.kill_switch_hotkey.clone();
            let runner = Some(Arc::new(TauriMainThreadRunner(state.app_handle.clone()))
                as Arc<dyn MainThreadRunner>);
            let rebind_res = crate::os_tools::run_on_main_thread_sync(runner.as_ref(), move || {
                match watcher.lock() {
                    Ok(mut w) => w.rebind_on_main_thread(&hotkey).map_err(|e| e.to_string()),
                    Err(_) => Err("Kill Switch watcher lock poisoned".to_string()),
                }
            })
            .ok_or_else(|| "failed to dispatch Kill Switch rebind to main thread".to_string())?;
            rebind_res?;
        } else {
            monitor
                .rebind_mirror_only(&saved.kill_switch_hotkey)
                .map_err(|e| e.to_string())?;
        }

        if let Some(gate) = state.host.voiceprint_gate() {
            gate.set_thresholds(saved.standard_threshold, saved.strict_threshold)
                .map_err(|e| e.to_string())?;
        }
        if let Ok(guard) = state.voice.lock() {
            if let Some(ref pipeline) = *guard {
                pipeline
                    .set_voiceprint_thresholds(saved.standard_threshold, saved.strict_threshold)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    })();

    if let Err(err) = apply_runtime {
        let _ = state.settings.update_safety_settings(previous);
        return Err(err);
    }

    Ok(saved)
}

#[tauri::command]
async fn respond_to_confirmation(
    state: tauri::State<'_, SharedHostState>,
    action_id: String,
    approved: bool,
) -> Result<bool, String> {
    let host = state.host.clone();
    // Touch ID (LAPolicy.deviceOwnerAuthentication) may prompt UI when approved, so offload from WebView IPC thread.
    tauri::async_runtime::spawn_blocking(move || host.submit_hud_confirmation(&action_id, approved))
        .await
        .map_err(|err| format!("confirmation response task failed: {err}"))?
        .map_err(String::from)
}

#[tauri::command]
fn clear_voiceprint_enrollment(
    state: tauri::State<'_, SharedHostState>,
) -> Result<VoiceprintUiSnapshot, String> {
    clone_voice_pipeline(&state)?
        .clear_voiceprint_enrollment()
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn get_memory_settings(
    state: tauri::State<'_, SharedHostState>,
) -> Result<MemorySettingsSnapshot, String> {
    state.settings.get_memory_settings().map_err(String::from)
}

#[tauri::command]
fn update_memory_settings(
    state: tauri::State<'_, SharedHostState>,
    memory: MemorySettingsSnapshot,
) -> Result<MemorySettingsSnapshot, String> {
    let saved = state
        .settings
        .update_memory_settings(memory)
        .map_err(String::from)?;
    let _ = state.host.sync_settings_if_connected();
    Ok(saved)
}

#[tauri::command]
async fn query_audit_logs(
    state: tauri::State<'_, SharedHostState>,
    query: AuditLogQuery,
) -> Result<AuditLogPage, String> {
    let host = state.host.clone();
    tauri::async_runtime::spawn_blocking(move || host.query_audit_logs(&query))
        .await
        .map_err(|err| format!("audit query task failed: {err}"))?
        .map_err(String::from)
}

#[tauri::command]
async fn purge_audit_logs(
    state: tauri::State<'_, SharedHostState>,
    request: AuditPurgeRequest,
) -> Result<AuditPurgeResult, String> {
    let host = state.host.clone();
    tauri::async_runtime::spawn_blocking(move || host.purge_audit_logs(&request))
        .await
        .map_err(|err| format!("audit purge task failed: {err}"))?
        .map_err(String::from)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_hud_state,
            get_byok_settings,
            update_byok_slots,
            update_speech_settings,
            set_provider_api_key,
            remove_provider_api_key,
            get_voiceprint_status,
            record_voiceprint_phrase,
            cancel_voiceprint_enrollment,
            skip_voiceprint_enrollment,
            clear_voiceprint_enrollment,
            get_safety_settings,
            update_safety_settings,
            respond_to_confirmation,
            get_memory_settings,
            update_memory_settings,
            query_audit_logs,
            purge_audit_logs
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let config_dir = app.path().app_config_dir().map_err(Box::new)?;
            let memory_db_path = config_dir.join("ultron_memory.db");
            let launcher = Arc::new(
                PythonSidecarLauncher::lazy().with_memory_db_path(memory_db_path.clone()),
            );
            let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
            let settings = Arc::new(
                ByokSettingsManager::load_or_default(
                    config_dir.join("byok_settings.json"),
                    KeychainStore::new(Arc::new(MacOsKeychainAdapter)),
                )
                .map_err(Box::new)?,
            );

            let session_nonce = generate_session_nonce().map_err(Box::new)?;
            let override_monitor = Arc::new(PhysicalInputOverrideMonitor::for_current_process(
                session_nonce,
            ));
            let os_executor = Arc::new(OsExecutor::new(
                override_monitor.clone(),
                Arc::new(EnigoSimulatorFactory),
            ));
            let main_thread: Arc<dyn MainThreadRunner> =
                Arc::new(TauriMainThreadRunner(app.handle().clone()));
            let tier1_executor = Arc::new(NativeOsToolExecutor::macos_with_main_thread(
                Some(os_executor.clone()),
                Some(main_thread),
            ));

            let hud = Arc::new(TauriHudHost::new(app.handle().clone()));
            let host = Arc::new(
                UltronHost::with_standby_linger(
                    sidecar,
                    Arc::new(TungsteniteIpcTransport),
                    hud,
                    Duration::from_secs(3),
                )
                .with_settings(settings.clone())
                .with_audit_store(Arc::new(SidecarCliAuditStore::new(memory_db_path)))
                .with_audio_output(Arc::new(MacOsAudioOutputAdapter::new()))
                .with_confirmation_announcer(Arc::new(SystemVoiceConfirmationAnnouncer))
                .with_os_executor(os_executor)
                .with_tool_executor(tier1_executor),
            );

            // Register Cmd+Shift+Esc Kill Switch on the main thread (Carbon RegisterEventHotKey,
            // zero TCC required, continues firing even under EnableSecureEventInput()).
            // Share one coalesced KillSwitchMonitor across Carbon, CGEventTap, and IOHIDManager
            // so a single chord never triggers triple abort storms.
            let ks_host = host.clone();
            let ks_callback: Arc<dyn Fn(KillSwitchSource) + Send + Sync> = Arc::new(move |_src| {
                let abort_host = ks_host.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = abort_host.abort_with_reason(AbortReason::KillSwitch);
                });
            });
            let initial_safety = settings.get_safety_settings().unwrap_or_default();
            let coalesce_window = Duration::from_millis(250);
            let (kill_switch_watcher, kill_switch_monitor) =
                match GlobalHotkeyWatcher::start_with_hotkey_on_main_thread(
                    &initial_safety.kill_switch_hotkey,
                    ks_callback.clone(),
                ) {
                    Ok((watcher, monitor)) => (
                        Some(Arc::new(Mutex::new(watcher))),
                        monitor.with_coalesce_window(coalesce_window),
                    ),
                    Err(err) => {
                        eprintln!("ULTRON Kill Switch Carbon hotkey registration failed: {err}");
                        (
                            None,
                            KillSwitchMonitor::new_mirror_only_with_hotkey(
                                &initial_safety.kill_switch_hotkey,
                                ks_callback,
                            )
                            .with_coalesce_window(coalesce_window),
                        )
                    }
                };

            #[cfg(target_os = "macos")]
            let cgevent_tap = {
                let tap_monitor = override_monitor.clone();
                let tap_host = host.clone();
                let tap_ks = kill_switch_monitor.clone();
                match MacOsCgEventTapHandle::start_with_kill_switch(
                    Some(kill_switch_monitor.clone()),
                    Arc::new(move |ev| {
                        match tap_monitor.evaluate_tap_event(ev) {
                            OverrideDecision::TriggerOverride(_) => {
                                let abort_host = tap_host.clone();
                                tauri::async_runtime::spawn_blocking(move || {
                                    let _ = abort_host
                                        .abort_with_reason(AbortReason::PhysicalInputOverride);
                                });
                            }
                            OverrideDecision::TriggerKillSwitch => {
                                tap_ks.trigger(KillSwitchSource::CgEventTapMirror);
                            }
                            OverrideDecision::IgnoredSelfSimulated
                            | OverrideDecision::IgnoredInactive
                            | OverrideDecision::IgnoredNonPhysical
                            | OverrideDecision::BelowThreshold { .. } => {}
                        }
                    }),
                ) {
                    Ok(handle) => Some(handle),
                    Err(err) => {
                        eprintln!("ULTRON Physical Input Override CGEventTap inactive: {err}");
                        None
                    }
                }
            };

            let resource_dir = app.path().resource_dir().ok();
            let voice_pipeline = match VoicePipeline::start_system_with_kill_switch(
                host.clone(),
                &config_dir,
                resource_dir.as_deref(),
                Some(kill_switch_monitor.clone()),
            ) {
                Ok(pipeline) => {
                    if let Err(err) = pipeline.set_voiceprint_thresholds(
                        initial_safety.standard_threshold,
                        initial_safety.strict_threshold,
                    ) {
                        eprintln!("ULTRON failed to apply persisted Voiceprint thresholds: {err}");
                    }
                    Some(Arc::new(pipeline))
                }
                Err(err) => {
                    eprintln!("ULTRON voice pipeline unavailable at launch: {err}");
                    None
                }
            };

            app.manage(SharedHostState {
                app_handle: app.handle().clone(),
                host: host.clone(),
                settings,
                voice: Mutex::new(voice_pipeline),
                safety: Mutex::new(Some(SafetyRuntimeGuards {
                    kill_switch_watcher,
                    kill_switch_monitor,
                    #[cfg(target_os = "macos")]
                    _cgevent_tap: cgevent_tap,
                })),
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
                if let Ok(mut safety) = state.safety.lock() {
                    *safety = None;
                }
                if let Ok(mut voice) = state.voice.lock() {
                    if let Some(pipeline) = voice.take() {
                        pipeline.shutdown();
                    }
                }
                let _ = state.host.shutdown();
            }
        }
        _ => {}
    });
}
