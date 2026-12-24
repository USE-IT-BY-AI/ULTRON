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
use crate::os_tools::shortcuts::{
    MacOsShortcutsAdapter, ShortcutsAdapter, ShortcutsPackInstallResult, ShortcutsPackStatus,
};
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
use crate::settings::crash_report::{
    record_scrubbed_crash_if_opted_in, sample_scrubbed_crash_report, PrivacySettingsSnapshot,
    RawCrashReport, ScrubbedCrashReport,
};
use crate::settings::credentials::{
    validate_configured_credentials, CredentialValidationSnapshot, CurlCredentialProbeClient,
};
use crate::settings::tcc::{
    MacOsTccDiagnosticsAdapter, TccDiagnosticsAdapter, TccDiagnosticsSnapshot, TccSettingsPane,
};
use crate::settings::updater::{
    OwnerApprovedUpdater, TauriUpdateBackend, UpdateStatusSnapshot,
};
use crate::settings::{
    ApiKeyProvider, ByokSettingsManager, ByokSettingsSnapshot, LlmSlotConfig,
    MemorySettingsSnapshot, OnboardingSettingsSnapshot, SafetySettingsSnapshot, SttConfig,
    TtsConfig,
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

type SpawnPromptFn = dyn Fn(&str) -> Option<std::process::Child> + Send + Sync;

struct ProcessConfirmationAnnouncer {
    state: Mutex<ActiveAnnouncement>,
    cvar: std::sync::Condvar,
    spawn_prompt: Box<SpawnPromptFn>,
}

struct ActiveAnnouncement {
    generation: u64,
    cancelled_gen: u64,
    announcing: bool,
    child: Option<std::process::Child>,
}

impl ProcessConfirmationAnnouncer {
    fn new(spawn_prompt: impl Fn(&str) -> Option<std::process::Child> + Send + Sync + 'static) -> Self {
        Self {
            state: Mutex::new(ActiveAnnouncement {
                generation: 0,
                cancelled_gen: 0,
                announcing: false,
                child: None,
            }),
            cvar: std::sync::Condvar::new(),
            spawn_prompt: Box::new(spawn_prompt),
        }
    }

    fn system_voice() -> Self {
        Self::new(|prompt| {
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("/usr/bin/say")
                    .arg("--")
                    .arg(prompt)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .ok()
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = prompt;
                None
            }
        })
    }

    fn format_prompt(action_label: &str) -> String {
        let has_arabic = action_label
            .chars()
            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
        if has_arabic {
            format!("تأكيد الإجراء: {action_label}")
        } else {
            format!("Confirm action: {action_label}")
        }
    }
}

impl ConfirmationAnnouncer for ProcessConfirmationAnnouncer {
    fn prefers_piper_tts(&self) -> bool {
        true
    }

    fn announce(&self, pending: &PendingConfirmation) {
        self.stop();
        // Reserve generation and mark announcing BEFORE spawning so a concurrent
        // stop() during fork/exec cancels this exact generation.
        let my_gen = match self.state.lock() {
            Ok(mut guard) => {
                let next = guard.generation.wrapping_add(1);
                guard.generation = next;
                guard.announcing = true;
                self.cvar.notify_all();
                next
            }
            Err(_) => return,
        };
        let prompt = Self::format_prompt(&pending.action_label);
        let child = (self.spawn_prompt)(&prompt);
        let orphaned_child = if let Ok(mut guard) = self.state.lock() {
            if guard.generation != my_gen || guard.cancelled_gen == my_gen {
                if guard.generation == my_gen {
                    guard.announcing = false;
                }
                self.cvar.notify_all();
                child
            } else {
                guard.announcing = child.is_some();
                guard.child = child;
                self.cvar.notify_all();
                None
            }
        } else {
            child
        };
        if let Some(mut child) = orphaned_child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn is_announcing(&self) -> bool {
        self.state.lock().is_ok_and(|g| g.announcing)
    }

    fn blocks_mic_until_done(&self) -> bool {
        true
    }

    fn wait_until_done(&self) -> bool {
        let my_gen = match self.state.lock() {
            Ok(guard) => {
                if guard.child.is_none() && !guard.announcing {
                    return guard.cancelled_gen != guard.generation;
                }
                guard.generation
            }
            Err(_) => return false,
        };
        loop {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return false,
            };
            if guard.generation != my_gen || guard.cancelled_gen == my_gen {
                return false;
            }
            let Some(child) = guard.child.as_mut() else {
                if guard.announcing {
                    let _ = self.cvar.wait_timeout(guard, Duration::from_millis(25));
                    continue;
                }
                return guard.cancelled_gen != my_gen;
            };
            match child.try_wait() {
                Ok(Some(_)) => {
                    guard.child = None;
                    guard.announcing = false;
                    self.cvar.notify_all();
                    return guard.cancelled_gen != my_gen;
                }
                Ok(None) => {
                    let _ = self.cvar.wait_timeout(guard, Duration::from_millis(25));
                }
                Err(_) => {
                    guard.child = None;
                    guard.announcing = false;
                    self.cvar.notify_all();
                    return false;
                }
            }
        }
    }

    fn stop(&self) {
        let old_child = if let Ok(mut guard) = self.state.lock() {
            guard.cancelled_gen = guard.generation;
            guard.announcing = false;
            let child = guard.child.take();
            self.cvar.notify_all();
            child
        } else {
            None
        };
        if let Some(mut child) = old_child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ProcessConfirmationAnnouncer {
    fn drop(&mut self) {
        self.stop();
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
    config_dir: std::path::PathBuf,
    host: Arc<UltronHost>,
    settings: Arc<ByokSettingsManager>,
    tcc: Arc<dyn TccDiagnosticsAdapter>,
    shortcuts: Arc<dyn ShortcutsAdapter>,
    updater: Arc<OwnerApprovedUpdater>,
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

fn synced_voiceprint_thresholds(
    state: &SharedHostState,
    fallback: (f32, f32),
) -> (f32, f32) {
    // SafetySettingsSnapshot is authoritative for thresholds while voiceprint.json
    // intentionally resets to build defaults on load so edits cannot weaken ADR-0001 invariants.
    match state.settings.get_safety_settings() {
        Ok(safety) => (safety.standard_threshold, safety.strict_threshold),
        Err(_) => fallback,
    }
}

fn with_synced_thresholds(
    state: &SharedHostState,
    mut ui: VoiceprintUiSnapshot,
) -> VoiceprintUiSnapshot {
    let (std_t, strict_t) =
        synced_voiceprint_thresholds(state, (ui.standard_threshold, ui.strict_threshold));
    ui.standard_threshold = std_t;
    ui.strict_threshold = strict_t;
    ui
}

#[tauri::command]
fn get_voiceprint_status(
    state: tauri::State<'_, SharedHostState>,
) -> Result<VoiceprintUiSnapshot, String> {
    if let Ok(guard) = state.voice.lock() {
        if let Some(pipeline) = guard.as_ref() {
            return Ok(with_synced_thresholds(&state, pipeline.voiceprint_status()));
        }
    }
    let store = crate::audio::voiceprint::VoiceprintProfileStore::load_or_default(
        state.config_dir.join("voiceprint.json"),
    )
    .map_err(|err| err.to_string())?;
    let snap = store.snapshot(false);
    Ok(with_synced_thresholds(
        &state,
        VoiceprintUiSnapshot {
            status: snap.status,
            enrolled_at_epoch_ms: snap.enrolled_at_epoch_ms,
            phrases_required: snap.phrases_required,
            phrases_recorded: if snap.status == crate::audio::voiceprint::VoiceprintStatus::Enrolled
            {
                snap.phrases_required
            } else {
                0
            },
            standard_threshold: snap.standard_threshold,
            strict_threshold: snap.strict_threshold,
            model_available: false,
            wake_word_models_available: false,
        },
    ))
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
    if let Ok(guard) = state.voice.lock() {
        if let Some(pipeline) = guard.as_ref() {
            return pipeline
                .skip_voiceprint_enrollment()
                .map_err(|err| err.to_string());
        }
    }
    let store = crate::audio::voiceprint::VoiceprintProfileStore::load_or_default(
        state.config_dir.join("voiceprint.json"),
    )
    .map_err(|err| err.to_string())?;
    let snap = store.skip_enrollment(false).map_err(|err| err.to_string())?;
    Ok(with_synced_thresholds(
        &state,
        VoiceprintUiSnapshot {
            status: snap.status,
            enrolled_at_epoch_ms: snap.enrolled_at_epoch_ms,
            phrases_required: snap.phrases_required,
            phrases_recorded: 0,
            standard_threshold: snap.standard_threshold,
            strict_threshold: snap.strict_threshold,
            model_available: false,
            wake_word_models_available: false,
        },
    ))
}

#[tauri::command]
fn get_safety_settings(
    state: tauri::State<'_, SharedHostState>,
) -> Result<SafetySettingsSnapshot, String> {
    state.settings.get_safety_settings().map_err(String::from)
}

fn apply_safety_runtime_with_rollback(
    previous: &SafetySettingsSnapshot,
    saved: &SafetySettingsSnapshot,
    mut rebind_hotkey: impl FnMut(&str) -> Result<(), String>,
    mut set_gate_thresholds: impl FnMut(f32, f32) -> Result<(), String>,
    mut set_pipeline_thresholds: impl FnMut(f32, f32) -> Result<(), String>,
) -> Result<(), String> {
    rebind_hotkey(&saved.kill_switch_hotkey)?;
    if let Err(err) = set_gate_thresholds(saved.standard_threshold, saved.strict_threshold) {
        let _ = rebind_hotkey(&previous.kill_switch_hotkey);
        return Err(err);
    }
    if let Err(err) = set_pipeline_thresholds(saved.standard_threshold, saved.strict_threshold) {
        let _ = set_gate_thresholds(previous.standard_threshold, previous.strict_threshold);
        let _ = rebind_hotkey(&previous.kill_switch_hotkey);
        return Err(err);
    }
    Ok(())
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

    let (watcher_arc, monitor) = match (|| -> Result<_, String> {
        let guard = state
            .safety
            .lock()
            .map_err(|_| "safety runtime lock poisoned".to_string())?;
        let runtime = guard
            .as_ref()
            .ok_or_else(|| "safety runtime is not initialized".to_string())?;
        Ok((
            runtime.kill_switch_watcher.clone(),
            runtime.kill_switch_monitor.clone(),
        ))
    })() {
        Ok(pair) => pair,
        Err(err) => {
            let _ = state.settings.update_safety_settings(previous);
            return Err(err);
        }
    };

    let apply_runtime = apply_safety_runtime_with_rollback(
        &previous,
        &saved,
        |hotkey| {
            if let Some(watcher) = watcher_arc.clone() {
                let owned_hotkey = hotkey.to_string();
                let runner = Some(Arc::new(TauriMainThreadRunner(state.app_handle.clone()))
                    as Arc<dyn MainThreadRunner>);
                let rebind_res =
                    crate::os_tools::run_on_main_thread_sync(runner.as_ref(), move || {
                        match watcher.lock() {
                            Ok(mut w) => w
                                .rebind_on_main_thread(&owned_hotkey)
                                .map_err(|e| e.to_string()),
                            Err(_) => Err("Kill Switch watcher lock poisoned".to_string()),
                        }
                    })
                    .ok_or_else(|| {
                        "failed to dispatch Kill Switch rebind to main thread".to_string()
                    })?;
                rebind_res
            } else {
                monitor
                    .rebind_mirror_only(hotkey)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        },
        |standard, strict| {
            if let Some(gate) = state.host.voiceprint_gate() {
                gate.set_thresholds(standard, strict)
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        },
        |standard, strict| {
            if let Ok(guard) = state.voice.lock() {
                if let Some(ref pipeline) = *guard {
                    pipeline
                        .set_voiceprint_thresholds(standard, strict)
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        },
    );

    if let Err(err) = apply_runtime {
        let _ = state.settings.update_safety_settings(previous);
        return Err(err);
    }

    let _ = state.host.sync_settings_if_connected();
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

#[tauri::command]
fn get_tcc_diagnostics(state: tauri::State<'_, SharedHostState>) -> TccDiagnosticsSnapshot {
    state.tcc.snapshot()
}

#[tauri::command]
fn open_tcc_settings_pane(
    state: tauri::State<'_, SharedHostState>,
    pane: TccSettingsPane,
) -> Result<(), String> {
    state.tcc.open_settings_pane(pane)
}

#[tauri::command]
async fn request_tcc_permission(
    state: tauri::State<'_, SharedHostState>,
    pane: TccSettingsPane,
) -> Result<TccDiagnosticsSnapshot, String> {
    let tcc = state.tcc.clone();
    tauri::async_runtime::spawn_blocking(move || tcc.request_permission(pane))
        .await
        .map_err(|err| format!("TCC permission request task failed: {err}"))?
}

#[tauri::command]
async fn get_shortcuts_pack_status(
    state: tauri::State<'_, SharedHostState>,
) -> Result<ShortcutsPackStatus, String> {
    let shortcuts = state.shortcuts.clone();
    tauri::async_runtime::spawn_blocking(move || shortcuts.pack_status())
        .await
        .map_err(|err| format!("Shortcuts Pack status task failed: {err}"))
}

#[tauri::command]
async fn install_shortcuts_pack(
    state: tauri::State<'_, SharedHostState>,
    names: Option<Vec<String>>,
    include_installed: Option<bool>,
) -> Result<ShortcutsPackInstallResult, String> {
    let shortcuts = state.shortcuts.clone();
    tauri::async_runtime::spawn_blocking(move || {
        shortcuts
            .install_pack(names.as_deref(), include_installed.unwrap_or(false))
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("Shortcuts Pack installer task failed: {err}"))?
}

#[tauri::command]
async fn validate_byok_credentials(
    state: tauri::State<'_, SharedHostState>,
) -> Result<CredentialValidationSnapshot, String> {
    let settings = state.settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        validate_configured_credentials(&settings, &CurlCredentialProbeClient)
    })
    .await
    .map_err(|err| format!("BYOK credential validation task failed: {err}"))?
}

#[tauri::command]
fn get_onboarding_settings(
    state: tauri::State<'_, SharedHostState>,
) -> Result<OnboardingSettingsSnapshot, String> {
    state.settings.get_onboarding_settings().map_err(String::from)
}

#[tauri::command]
fn set_screen_privacy_acknowledged(
    state: tauri::State<'_, SharedHostState>,
    acknowledged: bool,
) -> Result<OnboardingSettingsSnapshot, String> {
    state
        .settings
        .set_screen_privacy_acknowledged(acknowledged)
        .map_err(String::from)
}

#[tauri::command]
fn complete_onboarding(
    state: tauri::State<'_, SharedHostState>,
    screen_privacy_acknowledged: bool,
    credentials_validated: bool,
) -> Result<OnboardingSettingsSnapshot, String> {
    state
        .settings
        .complete_onboarding(screen_privacy_acknowledged, credentials_validated)
        .map_err(String::from)
}

#[tauri::command]
fn open_onboarding_window(state: tauri::State<'_, SharedHostState>) -> Result<(), String> {
    crate::tray::open_onboarding_window(&state.app_handle).map_err(|err| err.to_string())
}

#[tauri::command]
fn close_onboarding_window(state: tauri::State<'_, SharedHostState>) -> Result<(), String> {
    if let Some(window) = state.app_handle.get_webview_window("onboarding") {
        window.close().map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn get_update_status(state: tauri::State<'_, SharedHostState>) -> UpdateStatusSnapshot {
    state.updater.status()
}

#[tauri::command]
async fn check_for_updates(
    state: tauri::State<'_, SharedHostState>,
) -> Result<UpdateStatusSnapshot, String> {
    let updater = state.updater.clone();
    tauri::async_runtime::spawn_blocking(move || updater.check_for_updates())
        .await
        .map_err(|err| format!("update check task failed: {err}"))
}

#[tauri::command]
async fn install_approved_update(
    state: tauri::State<'_, SharedHostState>,
    version: String,
    approved: bool,
) -> Result<UpdateStatusSnapshot, String> {
    let updater = state.updater.clone();
    tauri::async_runtime::spawn_blocking(move || {
        updater.install_approved_update(&version, approved)
    })
    .await
    .map_err(|err| format!("update install task failed: {err}"))?
}

#[tauri::command]
fn dismiss_update(state: tauri::State<'_, SharedHostState>) -> UpdateStatusSnapshot {
    state.updater.dismiss_update()
}

#[tauri::command]
fn get_privacy_settings(
    state: tauri::State<'_, SharedHostState>,
) -> Result<PrivacySettingsSnapshot, String> {
    state.settings.get_privacy_settings().map_err(String::from)
}

#[tauri::command]
fn update_privacy_settings(
    state: tauri::State<'_, SharedHostState>,
    crash_reporting_enabled: bool,
) -> Result<PrivacySettingsSnapshot, String> {
    state
        .settings
        .update_privacy_settings(crash_reporting_enabled)
        .map_err(String::from)
}

#[tauri::command]
fn preview_scrubbed_crash_report(
    state: tauri::State<'_, SharedHostState>,
) -> ScrubbedCrashReport {
    let mut configured_keys = Vec::new();
    if let Ok((_, runtime)) = state.settings.resolve_runtime_config() {
        for key in [
            runtime.fast_router.api_key,
            runtime.vision_computer_use.api_key,
            runtime.stt.api_key,
            runtime.tts.api_key,
        ]
        .into_iter()
        .flatten()
        {
            if !key.trim().is_empty() {
                configured_keys.push(key);
            }
        }
    }
    let refs: Vec<&str> = configured_keys.iter().map(String::as_str).collect();
    let version = state.app_handle.package_info().version.to_string();
    sample_scrubbed_crash_report(&version, &refs)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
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
            purge_audit_logs,
            get_tcc_diagnostics,
            open_tcc_settings_pane,
            request_tcc_permission,
            get_shortcuts_pack_status,
            install_shortcuts_pack,
            validate_byok_credentials,
            get_onboarding_settings,
            set_screen_privacy_acknowledged,
            complete_onboarding,
            open_onboarding_window,
            close_onboarding_window,
            get_update_status,
            check_for_updates,
            install_approved_update,
            dismiss_update,
            get_privacy_settings,
            update_privacy_settings,
            preview_scrubbed_crash_report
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
                .with_confirmation_announcer(Arc::new(ProcessConfirmationAnnouncer::system_voice()))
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

            let initial_reauth = settings
                .is_screen_recording_reauth_required()
                .unwrap_or(false);
            let reauth_settings = settings.clone();
            crate::settings::tcc::init_screen_recording_reauth_persistence(
                initial_reauth,
                Arc::new(move |required| {
                    let _ = reauth_settings.set_screen_recording_reauth_required(required);
                }),
            );
            let tcc: Arc<dyn TccDiagnosticsAdapter> = Arc::new(MacOsTccDiagnosticsAdapter::system());
            let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
            let updater = Arc::new(OwnerApprovedUpdater::new(Arc::new(TauriUpdateBackend::new(
                app.handle().clone(),
            ))));
            let panic_settings = settings.clone();
            let panic_report_path = config_dir.join("last_crash_report.json");
            let panic_app_version = app.package_info().version.to_string();
            let prev_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let opted_in = panic_settings
                    .get_privacy_settings()
                    .map(|p| p.crash_reporting_enabled)
                    .unwrap_or(false);
                if opted_in {
                    let raw = RawCrashReport {
                        app_version: panic_app_version.clone(),
                        os_version: std::env::consts::OS.to_string(),
                        arch: std::env::consts::ARCH.to_string(),
                        component: "rust_host".to_string(),
                        error_kind: "panic".to_string(),
                        message: info.to_string(),
                        ..Default::default()
                    };
                    let known_owned = panic_settings.known_api_keys_snapshot_nonblocking();
                    let known_refs: Vec<&str> = known_owned.iter().map(String::as_str).collect();
                    let _ = record_scrubbed_crash_if_opted_in(
                        true,
                        &panic_report_path,
                        &raw,
                        &known_refs,
                    );
                }
                prev_hook(info);
            }));
            let show_onboarding_on_launch = settings
                .get_onboarding_settings()
                .map(|s| !s.onboarding_completed)
                .unwrap_or(true);

            app.manage(SharedHostState {
                app_handle: app.handle().clone(),
                config_dir,
                host: host.clone(),
                settings,
                tcc,
                shortcuts,
                updater,
                voice: Mutex::new(voice_pipeline),
                safety: Mutex::new(Some(SafetyRuntimeGuards {
                    kill_switch_watcher,
                    kill_switch_monitor,
                    #[cfg(target_os = "macos")]
                    _cgevent_tap: cgevent_tap,
                })),
            });
            setup_tray(app, host.clone())?;
            if show_onboarding_on_launch {
                // Keep HUD WKWebView destroyed in Standby (ADR-0006); open only the Onboarding window on first launch.
                if let Err(err) = crate::tray::open_onboarding_window(app.handle()) {
                    eprintln!("ULTRON failed to open first-run Onboarding wizard: {err}");
                }
            }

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[cfg(unix)]
    #[test]
    fn process_confirmation_announcer_terminates_active_child_on_stop() {
        let pending = PendingConfirmation {
            action_id: "ann-1".to_string(),
            action_label: "Delete file".to_string(),
            reason: "File deletion".to_string(),
            category: crate::safety::CategoryLock::FileDeletion,
            touch_id_required: false,
            timeout_ms: 15_000,
            prompt_kind: None,
            confirm_label: None,
            cancel_label: None,
            confirm_hotkey: None,
        };

        let quick = ProcessConfirmationAnnouncer::new(|_| {
            std::process::Command::new("/usr/bin/true").spawn().ok()
        });
        quick.announce(&pending);
        assert!(quick.wait_until_done());

        let slow = Arc::new(ProcessConfirmationAnnouncer::new(|_| {
            std::process::Command::new("/bin/sleep")
                .arg("10")
                .spawn()
                .ok()
        }));
        slow.announce(&pending);
        let slow_waiter = slow.clone();
        let waiter = std::thread::spawn(move || slow_waiter.wait_until_done());
        std::thread::sleep(Duration::from_millis(60));
        let start = Instant::now();
        slow.stop();
        assert!(!waiter.join().unwrap());
        assert!(!slow.is_announcing());
        assert!(start.elapsed() < Duration::from_secs(2));

        // Concurrent stop() during spawn_prompt must immediately reap the newly spawned child.
        let (spawn_entered_tx, spawn_entered_rx) = std::sync::mpsc::channel();
        let (allow_spawn_tx, allow_spawn_rx) = std::sync::mpsc::channel();
        let allow_rx = Mutex::new(Some(allow_spawn_rx));
        let race_ann = Arc::new(ProcessConfirmationAnnouncer::new(move |_| {
            let _ = spawn_entered_tx.send(());
            if let Some(rx) = allow_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
            std::process::Command::new("/bin/sleep").arg("10").spawn().ok()
        }));
        let race_ann_bg = race_ann.clone();
        let pending_race = pending.clone();
        let spawner = std::thread::spawn(move || race_ann_bg.announce(&pending_race));
        spawn_entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(race_ann.is_announcing());
        race_ann.stop();
        assert!(!race_ann.is_announcing());
        allow_spawn_tx.send(()).unwrap();
        spawner.join().unwrap();
        assert!(!race_ann.is_announcing());
        assert!(!race_ann.wait_until_done());
    }

    #[test]
    fn packaging_manifests_and_entitlements_satisfy_macos15_hardened_runtime() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let tauri_conf: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("tauri.conf.json")).expect("read tauri.conf.json"),
        )
        .expect("parse tauri.conf.json");

        assert_eq!(
            tauri_conf.get("identifier").and_then(|v| v.as_str()),
            Some("com.ultron.assistant")
        );
        assert_eq!(
            tauri_conf.pointer("/bundle/macOS/minimumSystemVersion").and_then(|v| v.as_str()),
            Some("15.0")
        );
        assert_eq!(
            tauri_conf.pointer("/bundle/macOS/hardenedRuntime").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            tauri_conf.pointer("/bundle/macOS/entitlements").and_then(|v| v.as_str()),
            Some("entitlements.plist")
        );
        assert_eq!(
            tauri_conf.pointer("/plugins/updater/requireSignedVersion").and_then(|v| v.as_bool()),
            Some(true)
        );
        let csp = tauri_conf
            .pointer("/app/security/csp")
            .and_then(|v| v.as_str())
            .expect("app.security.csp must be a strict non-null policy string");
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("script-src 'self'"));
        let script_src = csp
            .split(';')
            .map(str::trim)
            .find(|d| d.starts_with("script-src "))
            .expect("CSP must declare script-src");
        assert!(!script_src.contains("'unsafe-inline'"));
        assert!(!script_src.contains("'unsafe-eval'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("connect-src") && csp.contains("ipc:") && csp.contains("http://ipc.localhost"));

        let capabilities: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("capabilities/default.json"))
                .expect("read capabilities/default.json"),
        )
        .expect("parse capabilities");
        let perms: Vec<&str> = capabilities
            .get("permissions")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .collect();
        // WebView must never hold raw updater:default permissions, guaranteeing Owner approval in Rust.
        assert!(!perms.iter().any(|p| p.starts_with("updater:")));

        let info_plist = std::fs::read_to_string(root.join("Info.plist")).expect("read Info.plist");
        for required_key in [
            "NSMicrophoneUsageDescription",
            "NSAppleEventsUsageDescription",
            "NSCalendarsFullAccessUsageDescription",
            "NSRemindersFullAccessUsageDescription",
            "NSContactsUsageDescription",
            "NSScreenCaptureUsageDescription",
        ] {
            assert!(
                info_plist.contains(&format!("<key>{required_key}</key>")),
                "Info.plist missing {required_key}"
            );
        }

        for plist_name in ["entitlements.plist", "sidecar.entitlements"] {
            let content = std::fs::read_to_string(root.join(plist_name))
                .unwrap_or_else(|e| panic!("read {plist_name}: {e}"));
            assert!(content.contains("com.apple.security.cs.allow-unsigned-executable-memory"));
            assert!(!content.contains("com.apple.security.get-task-allow"));
            assert!(!content.contains("com.apple.security.cs.disable-library-validation"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apple_silicon_non_interactive_hardware_and_ort_smoke_check() {
        use crate::audio::capture::MonoResampler16k;
        use crate::audio::ort_support::{
            create_cpu_ep_session_from_memory, test_support::build_minimal_identity_onnx,
        };
        use crate::safety::iohid::check_input_monitoring_access_code;
        use cpal::traits::HostTrait;

        fn current_rss_kb() -> u64 {
            let rss_output = std::process::Command::new("/bin/ps")
                .args(["-o", "rss=", "-p", &std::process::id().to_string()])
                .output()
                .expect("ps rss query");
            assert!(rss_output.status.success());
            String::from_utf8_lossy(&rss_output.stdout)
                .trim()
                .parse()
                .expect("parse RSS KiB")
        }

        // 1. Strictly non-blocking macOS TCC preflight probes (avoid AEDeterminePermissionToAutomateTarget,
        //    which can block on appleeventsd/tccd inside a non-bundled test runner).
        let _ax = unsafe { objc2_application_services::AXIsProcessTrusted() };
        let _listen = objc2_core_graphics::CGPreflightListenEventAccess();
        let _screen = objc2_core_graphics::CGPreflightScreenCaptureAccess();
        let _iohid_code = check_input_monitoring_access_code();

        // 2. Confirm cpal host enumerates devices non-interactively and resamples 48 kHz stereo -> 16 kHz mono.
        let host = cpal::default_host();
        let _ = host.default_input_device();
        let mut resampler = MonoResampler16k::new(48_000, 2).expect("create 48k->16k resampler");
        let stereo_48k = vec![0.1f32; 4_096 * 2];
        let mono_16k = resampler
            .push_interleaved(&stereo_48k)
            .expect("resample stereo 48k to mono 16k");
        assert!(!mono_16k.is_empty());

        // 3. Measure ORT single-threaded CPU EP Standby RSS delta (must stay <= 50 MiB).
        let rss_before_kb = current_rss_kb();
        let model = build_minimal_identity_onnx();
        let _session = create_cpu_ep_session_from_memory(&model)
            .expect("single-threaded CPU EP session initializes");
        let rss_after_kb = current_rss_kb();
        let delta_kb = rss_after_kb.saturating_sub(rss_before_kb);
        assert!(
            delta_kb <= 50 * 1024,
            "ORT Standby session RSS delta exceeded 50 MiB: {delta_kb} KiB"
        );
    }

    #[test]
    fn update_safety_settings_rollback_restores_hotkey_and_gate_thresholds() {
        let previous = SafetySettingsSnapshot {
            kill_switch_hotkey: "Cmd+Shift+Escape".to_string(),
            standard_threshold: 0.60,
            strict_threshold: 0.75,
            ..SafetySettingsSnapshot::default()
        };
        let saved = SafetySettingsSnapshot {
            kill_switch_hotkey: "Ctrl+Option+K".to_string(),
            standard_threshold: 0.65,
            strict_threshold: 0.85,
            ..SafetySettingsSnapshot::default()
        };

        // Case 1: pipeline threshold update fails -> rolls back gate thresholds AND hotkey.
        let mut live_hotkey = previous.kill_switch_hotkey.clone();
        let mut live_gate = (previous.standard_threshold, previous.strict_threshold);
        let err = apply_safety_runtime_with_rollback(
            &previous,
            &saved,
            |hk| {
                live_hotkey = hk.to_string();
                Ok(())
            },
            |std_t, str_t| {
                live_gate = (std_t, str_t);
                Ok(())
            },
            |_std_t, _str_t| Err("pipeline rejected thresholds".to_string()),
        )
        .expect_err("expected pipeline error");
        assert!(err.contains("pipeline rejected"));
        assert_eq!(live_hotkey, "Cmd+Shift+Escape");
        assert_eq!(live_gate, (0.60, 0.75));

        // Case 2: gate threshold update fails -> rolls back hotkey.
        let mut live_hotkey2 = previous.kill_switch_hotkey.clone();
        let err2 = apply_safety_runtime_with_rollback(
            &previous,
            &saved,
            |hk| {
                live_hotkey2 = hk.to_string();
                Ok(())
            },
            |_std_t, _str_t| Err("gate rejected thresholds".to_string()),
            |_std_t, _str_t| panic!("pipeline must not run if gate failed"),
        )
        .expect_err("expected gate error");
        assert!(err2.contains("gate rejected"));
        assert_eq!(live_hotkey2, "Cmd+Shift+Escape");
    }
}
