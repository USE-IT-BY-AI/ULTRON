use crate::audio::voiceprint::{VerificationOutcome, VerificationTier, VoiceprintGate};
use crate::audio::{
    AudioError, AudioOutputAdapter, NoopAudioOutputAdapter, PostVadAudioBuffer,
};
use crate::ipc::{
    AudioEncoding, AudioReplyPayload, AudioSynthesizeResult, AudioTranscribeResult, CommandResult,
    IpcCapabilities,
    IpcError, IpcInbound, IpcOutbound, IpcReceiver, IpcSender, IpcTransport, OsToolCandidate,
    OsToolRequest, OsToolResponse, OsToolStatus, UiStateUpdate, UltronState,
};
use crate::os_tools::OsExecutor;
use crate::safety::{
    classify_action_risk_with_custom_keywords, classify_spoken_confirmation_intent, ActionRisk,
    ConfirmationChannel, ConfirmationGateEngine, CustomKeywordFilter, GateOutcome, HidEventSource,
    LocalAuthenticationAuthenticator, PendingConfirmation, SensitiveActionTarget,
    SpokenConfirmationIntent,
};
use crate::settings::audit::{
    AuditAppendRequest, AuditLogPage, AuditLogQuery, AuditLogStore, AuditOutcomeKind,
    AuditPurgeRequest, AuditPurgeResult, NoopAuditLogStore, VoiceprintAuditStatus,
};
use crate::settings::{ByokSettingsManager, SafetySettingsSnapshot, SettingsError};
use crate::sidecar::{SidecarError, SidecarManager};
use base64::Engine as _;
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    Sidecar(SidecarError),
    Ipc(IpcError),
    Settings(SettingsError),
    Audio(AudioError),
    Hud(String),
    Protocol(String),
    LockPoisoned,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sidecar(err) => write!(f, "{err}"),
            Self::Ipc(err) => write!(f, "{err}"),
            Self::Settings(err) => write!(f, "{err}"),
            Self::Audio(err) => write!(f, "{err}"),
            Self::Hud(msg) => write!(f, "HUD error: {msg}"),
            Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            Self::LockPoisoned => write!(f, "host lock poisoned"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<SidecarError> for HostError {
    fn from(err: SidecarError) -> Self {
        Self::Sidecar(err)
    }
}

impl From<IpcError> for HostError {
    fn from(err: IpcError) -> Self {
        Self::Ipc(err)
    }
}

impl From<SettingsError> for HostError {
    fn from(err: SettingsError) -> Self {
        Self::Settings(err)
    }
}

impl From<AudioError> for HostError {
    fn from(err: AudioError) -> Self {
        Self::Audio(err)
    }
}

impl From<HostError> for String {
    fn from(err: HostError) -> Self {
        err.to_string()
    }
}

pub trait HudWindowHost: Send + Sync {
    fn ensure_hud_created(&self) -> Result<(), String>;
    fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String>;
    fn destroy_hud(&self) -> Result<(), String>;
    fn is_hud_active(&self) -> bool;
}

pub trait AudioCaptureController: Send + Sync {
    fn set_paused(&self, paused: bool) -> Result<(), AudioError>;
    fn abort_capture(&self);
    fn begin_follow_up_window(&self) -> Result<(), AudioError> {
        Err(AudioError::Capture("follow-up window not active".to_string()))
    }
    fn begin_confirmation_window(&self, _duration: Duration) -> Result<(), AudioError> {
        self.begin_follow_up_window()
    }
    fn ensure_confirmation_window(&self, duration: Duration) -> Result<(), AudioError> {
        self.begin_confirmation_window(duration)
    }
}

#[derive(Default)]
pub struct NoopAudioCaptureController;

impl AudioCaptureController for NoopAudioCaptureController {
    fn set_paused(&self, _paused: bool) -> Result<(), AudioError> {
        Ok(())
    }

    fn abort_capture(&self) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortReason {
    KillSwitch,
    PhysicalInputOverride,
    HostAbort,
}

impl AbortReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KillSwitch => "kill_switch",
            Self::PhysicalInputOverride => "physical_input_override",
            Self::HostAbort => "host_abort",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AmbiguousToolPayload {
    pub summary: String,
    pub is_safe: bool,
    pub rankable: bool,
    pub candidates: Vec<OsToolCandidate>,
    pub question: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolExecutionOutcome {
    Executed(String),
    ExecutedWithData {
        summary: String,
        data: serde_json::Value,
    },
    Ambiguous(AmbiguousToolPayload),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PreparedSensitiveTarget {
    Ready { confirmation_label: String },
    Ambiguous(AmbiguousToolPayload),
}

pub trait ToolExecutor: Send + Sync {
    fn resolve_action_target(
        &self,
        _request: &OsToolRequest,
    ) -> Result<Option<SensitiveActionTarget>, String> {
        Ok(None)
    }

    fn prepare_sensitive_target(
        &self,
        _request: &OsToolRequest,
    ) -> Result<Option<PreparedSensitiveTarget>, String> {
        Ok(None)
    }

    fn execute_outcome(&self, request: &OsToolRequest) -> Result<ToolExecutionOutcome, String> {
        self.execute(request).map(ToolExecutionOutcome::Executed)
    }

    fn execute(&self, request: &OsToolRequest) -> Result<String, String>;
}

#[derive(Default)]
pub struct NoopToolExecutor;

impl ToolExecutor for NoopToolExecutor {
    fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
        Ok(request.action_label.clone())
    }
}

pub trait ConfirmationAnnouncer: Send + Sync {
    fn announce(&self, pending: &PendingConfirmation);
    /// Returns true while an asynchronous confirmation announcement is actively running.
    fn is_announcing(&self) -> bool {
        false
    }
    /// Returns true if `announce()` runs asynchronously and the host should delay
    /// opening the confirmation microphone window until `wait_until_done()` returns.
    fn blocks_mic_until_done(&self) -> bool {
        false
    }
    /// Returns true when the host should prefer local offline Piper TTS over this announcer
    /// whenever the Python Sidecar is already warm (falling back here if cold/unavailable).
    fn prefers_piper_tts(&self) -> bool {
        false
    }
    /// Waits for the active announcement to finish. Returns `true` if it finished
    /// naturally or `false` if interrupted/cancelled via `stop()`.
    fn wait_until_done(&self) -> bool {
        true
    }
    /// Immediately stops any in-flight confirmation announcement.
    fn stop(&self) {}
}

#[derive(Default)]
pub struct NoopConfirmationAnnouncer;

impl ConfirmationAnnouncer for NoopConfirmationAnnouncer {
    fn announce(&self, _pending: &PendingConfirmation) {}
}

const AUDIT_RPC_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
enum AuditRpcResponse {
    Query(AuditLogPage),
    Purge(AuditPurgeResult),
    Append { ok: bool },
}

#[derive(Debug, Clone)]
enum AuditRpcFailure {
    Transport,
    AppError(String),
}

type PendingAuditWaiters =
    Arc<Mutex<HashMap<String, mpsc::Sender<Result<AuditRpcResponse, AuditRpcFailure>>>>>;

fn fail_pending_audit(pending_map: &PendingAuditWaiters) {
    if let Ok(mut map) = pending_map.lock() {
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(AuditRpcFailure::Transport));
        }
    }
}

type PendingTranscribeWaiters =
    Arc<Mutex<HashMap<String, mpsc::Sender<Result<AudioTranscribeResult, HostError>>>>>;

type PendingSynthesisWaiters =
    Arc<Mutex<HashMap<String, mpsc::Sender<Result<AudioSynthesizeResult, HostError>>>>>;

fn fail_pending_transcriptions(pending_map: &PendingTranscribeWaiters, err: &HostError) {
    if let Ok(mut map) = pending_map.lock() {
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(err.clone()));
        }
    }
}

fn fail_pending_syntheses(pending_map: &PendingSynthesisWaiters, err: &HostError) {
    if let Ok(mut map) = pending_map.lock() {
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(err.clone()));
        }
    }
}

struct DispatcherIpcReceiver {
    rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
    _reader: Option<std::thread::JoinHandle<()>>,
}

impl IpcReceiver for DispatcherIpcReceiver {
    fn recv(&mut self) -> Result<Option<IpcInbound>, IpcError> {
        match self.rx.recv() {
            Ok(item) => item,
            Err(_) => Ok(None),
        }
    }
}

pub struct UltronHost {
    sidecar: Mutex<SidecarManager>,
    command_gate: Mutex<()>,
    pause_gate: Mutex<()>,
    transport: Arc<dyn IpcTransport>,
    hud: Arc<dyn HudWindowHost>,
    audio_output: Arc<dyn AudioOutputAdapter>,
    audio_capture: Mutex<Arc<dyn AudioCaptureController>>,
    voiceprint_gate: Mutex<Option<Arc<VoiceprintGate>>>,
    confirmation_engine: Mutex<Arc<ConfirmationGateEngine>>,
    tool_executor: Mutex<Arc<dyn ToolExecutor>>,
    confirmation_announcer: Mutex<Arc<dyn ConfirmationAnnouncer>>,
    os_executor: Mutex<Option<Arc<OsExecutor>>>,
    audit_store: Mutex<Arc<dyn AuditLogStore>>,
    settings: Option<Arc<ByokSettingsManager>>,
    synced_config_revision: Mutex<Option<u64>>,
    session_sender: Mutex<Option<Arc<dyn IpcSender>>>,
    session_receiver: Mutex<Option<Box<dyn IpcReceiver>>>,
    pending_transcriptions: PendingTranscribeWaiters,
    pending_syntheses: PendingSynthesisWaiters,
    pending_audit: PendingAuditWaiters,
    hud_gate: Mutex<()>,
    capture_state_gate: Arc<Mutex<()>>,
    latest_state: Mutex<UiStateUpdate>,
    abort_signal: Arc<(Mutex<bool>, Condvar)>,
    pending_abort_acks: AtomicUsize,
    paused: Arc<AtomicBool>,
    standby_linger: Duration,
    next_command_seq: AtomicU64,
    auth_notice_epoch: AtomicU64,
}

fn collect_json_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for val in map.values() {
                collect_json_strings(val, out);
            }
        }
        _ => {}
    }
}

fn format_request_arguments_context(args: Option<&serde_json::Value>) -> Option<String> {
    let mut parts = Vec::new();
    collect_json_strings(args?, &mut parts);
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

impl UltronHost {
    pub fn new(
        sidecar: SidecarManager,
        transport: Arc<dyn IpcTransport>,
        hud: Arc<dyn HudWindowHost>,
    ) -> Self {
        Self::with_standby_linger(sidecar, transport, hud, Duration::ZERO)
    }

    pub fn with_standby_linger(
        sidecar: SidecarManager,
        transport: Arc<dyn IpcTransport>,
        hud: Arc<dyn HudWindowHost>,
        standby_linger: Duration,
    ) -> Self {
        Self {
            sidecar: Mutex::new(sidecar),
            command_gate: Mutex::new(()),
            pause_gate: Mutex::new(()),
            transport,
            hud,
            audio_output: Arc::new(NoopAudioOutputAdapter),
            audio_capture: Mutex::new(Arc::new(NoopAudioCaptureController)),
            voiceprint_gate: Mutex::new(None),
            confirmation_engine: Mutex::new(Arc::new(ConfirmationGateEngine::new(Arc::new(
                LocalAuthenticationAuthenticator::default(),
            )))),
            tool_executor: Mutex::new(Arc::new(NoopToolExecutor)),
            confirmation_announcer: Mutex::new(Arc::new(NoopConfirmationAnnouncer)),
            os_executor: Mutex::new(None),
            audit_store: Mutex::new(Arc::new(NoopAuditLogStore)),
            settings: None,
            synced_config_revision: Mutex::new(None),
            session_sender: Mutex::new(None),
            session_receiver: Mutex::new(None),
            pending_transcriptions: Arc::new(Mutex::new(HashMap::new())),
            pending_syntheses: Arc::new(Mutex::new(HashMap::new())),
            pending_audit: Arc::new(Mutex::new(HashMap::new())),
            hud_gate: Mutex::new(()),
            capture_state_gate: Arc::new(Mutex::new(())),
            latest_state: Mutex::new(UiStateUpdate::new(UltronState::Standby, "", "")),
            abort_signal: Arc::new((Mutex::new(false), Condvar::new())),
            pending_abort_acks: AtomicUsize::new(0),
            paused: Arc::new(AtomicBool::new(false)),
            standby_linger,
            next_command_seq: AtomicU64::new(1),
            auth_notice_epoch: AtomicU64::new(0),
        }
    }

    pub fn with_settings(mut self, settings: Arc<ByokSettingsManager>) -> Self {
        self.settings = Some(settings);
        self
    }

    pub fn with_audio_output(mut self, audio_output: Arc<dyn AudioOutputAdapter>) -> Self {
        self.audio_output = audio_output;
        self
    }

    pub fn with_audit_store(self, store: Arc<dyn AuditLogStore>) -> Self {
        if let Ok(mut guard) = self.audit_store.lock() {
            *guard = store;
        }
        self
    }

    fn send_audit_rpc(
        &self,
        make_msg: impl FnOnce(String) -> IpcOutbound,
    ) -> Option<Result<AuditRpcResponse, AuditRpcFailure>> {
        let sender = self
            .session_sender
            .lock()
            .ok()
            .and_then(|guard| guard.clone())?;
        let seq = self.next_command_seq.fetch_add(1, Ordering::SeqCst);
        let req_id = format!("audit-{seq}");
        let (tx, rx) = mpsc::channel();
        if let Ok(mut map) = self.pending_audit.lock() {
            map.insert(req_id.clone(), tx);
        } else {
            return Some(Err(AuditRpcFailure::Transport));
        }

        if sender.send(&make_msg(req_id.clone())).is_err() {
            if let Ok(mut map) = self.pending_audit.lock() {
                map.remove(&req_id);
            }
            return Some(Err(AuditRpcFailure::Transport));
        }

        match rx.recv_timeout(AUDIT_RPC_TIMEOUT) {
            Ok(res) => Some(res),
            Err(_) => {
                if let Ok(mut map) = self.pending_audit.lock() {
                    map.remove(&req_id);
                }
                Some(Err(AuditRpcFailure::Transport))
            }
        }
    }

    pub fn query_audit_logs(&self, query: &AuditLogQuery) -> Result<AuditLogPage, HostError> {
        if let Some(ws_res) = self.send_audit_rpc(|id| IpcOutbound::AuditQuery {
            id,
            query: query.clone(),
        }) {
            match ws_res {
                Ok(AuditRpcResponse::Query(page)) => return Ok(page),
                Err(AuditRpcFailure::AppError(msg)) => return Err(HostError::Protocol(msg)),
                Ok(_) | Err(AuditRpcFailure::Transport) => {}
            }
        }
        let store = self
            .audit_store
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone();
        Ok(store.query_entries(query)?)
    }

    pub fn purge_audit_logs(&self, request: &AuditPurgeRequest) -> Result<AuditPurgeResult, HostError> {
        if let Some(ws_res) = self.send_audit_rpc(|id| IpcOutbound::AuditPurge {
            id,
            owner_confirmed: true,
            request: request.clone(),
        }) {
            match ws_res {
                Ok(AuditRpcResponse::Purge(result)) => return Ok(result),
                Err(AuditRpcFailure::AppError(msg)) => {
                    return Err(HostError::Settings(SettingsError::Validation(msg)))
                }
                Ok(_) | Err(AuditRpcFailure::Transport) => {}
            }
        }
        let store = self
            .audit_store
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone();
        Ok(store.purge_entries(request)?)
    }

    pub fn record_audit_event(&self, event: AuditAppendRequest) {
        if let Some(ws_res) = self.send_audit_rpc(|id| IpcOutbound::AuditAppend {
            id,
            request: event.clone(),
        }) {
            if matches!(ws_res, Ok(AuditRpcResponse::Append { ok: true })) {
                return;
            }
        }
        if let Ok(store) = self.audit_store.lock().map(|g| g.clone()) {
            let _ = store.append_entry(&event);
        }
    }

    pub fn with_voiceprint_gate(self, gate: Arc<VoiceprintGate>) -> Self {
        if let Ok(mut guard) = self.voiceprint_gate.lock() {
            *guard = Some(gate);
        }
        self
    }

    pub fn with_os_executor(self, executor: Arc<OsExecutor>) -> Self {
        if let Ok(mut guard) = self.os_executor.lock() {
            *guard = Some(executor);
        }
        self
    }

    pub fn set_os_executor(&self, executor: Option<Arc<OsExecutor>>) -> Result<(), HostError> {
        let mut guard = self
            .os_executor
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        *guard = executor;
        Ok(())
    }

    fn os_executor(&self) -> Option<Arc<OsExecutor>> {
        self.os_executor.lock().ok().and_then(|g| g.clone())
    }

    pub fn abort_with_reason(&self, reason: AbortReason) -> Result<(), HostError> {
        self.send_abort_signal_with_reason(reason.as_str(), true)?;
        self.reset_to_resting_state()
    }

    pub fn set_voiceprint_gate(&self, gate: Option<Arc<VoiceprintGate>>) -> Result<(), HostError> {
        let mut guard = self
            .voiceprint_gate
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        *guard = gate;
        Ok(())
    }

    pub fn voiceprint_gate(&self) -> Option<Arc<VoiceprintGate>> {
        self.voiceprint_gate.lock().ok().and_then(|g| g.clone())
    }

    pub fn with_confirmation_engine(self, engine: Arc<ConfirmationGateEngine>) -> Self {
        if let Ok(mut guard) = self.confirmation_engine.lock() {
            *guard = engine;
        }
        self
    }

    pub fn confirmation_engine(&self) -> Arc<ConfirmationGateEngine> {
        self.confirmation_engine
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| {
                Arc::new(ConfirmationGateEngine::new(Arc::new(
                    LocalAuthenticationAuthenticator::default(),
                )))
            })
    }

    pub fn with_tool_executor(self, executor: Arc<dyn ToolExecutor>) -> Self {
        if let Ok(mut guard) = self.tool_executor.lock() {
            *guard = executor;
        }
        self
    }

    pub fn with_confirmation_announcer(self, announcer: Arc<dyn ConfirmationAnnouncer>) -> Self {
        if let Ok(mut guard) = self.confirmation_announcer.lock() {
            *guard = announcer;
        }
        self
    }

    pub fn submit_hud_confirmation(
        &self,
        action_id: &str,
        approved: bool,
    ) -> Result<bool, HostError> {
        let handled = self
            .confirmation_engine()
            .submit_hud_decision(action_id, approved)
            .map_err(HostError::Protocol)?;
        if handled {
            self.confirmation_announcer().stop();
        }
        Ok(handled)
    }

    pub fn submit_confirm_hotkey(&self, source: HidEventSource) -> Result<bool, HostError> {
        let handled = self
            .confirmation_engine()
            .submit_confirm_hotkey(None, source)
            .map_err(HostError::Protocol)?;
        if handled {
            self.confirmation_announcer().stop();
        }
        Ok(handled)
    }

    fn tool_executor(&self) -> Arc<dyn ToolExecutor> {
        self.tool_executor
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| Arc::new(NoopToolExecutor))
    }

    fn confirmation_announcer(&self) -> Arc<dyn ConfirmationAnnouncer> {
        self.confirmation_announcer
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| Arc::new(NoopConfirmationAnnouncer))
    }

    pub fn set_audio_capture_controller(
        &self,
        controller: Arc<dyn AudioCaptureController>,
    ) -> Result<(), HostError> {
        let mut guard = self
            .audio_capture
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        *guard = controller;
        Ok(())
    }

    pub fn notify_voiceprint_auth_failure(&self) -> Result<u64, HostError> {
        let mut update = UiStateUpdate::with_notice(
            UltronState::Standby,
            "",
            "",
            "Voiceprint not recognized. Try the Push-to-Talk Hotkey (Right Option) or manually re-enroll in Settings.",
        );
        if self.is_paused() {
            update.state = UltronState::Paused;
        }
        self.apply_hud_state_update(update)?;
        Ok(self.auth_notice_epoch.load(Ordering::SeqCst))
    }

    pub fn clear_auth_notice_if_epoch(&self, expected_epoch: u64) -> Result<(), HostError> {
        if self.auth_notice_epoch.load(Ordering::SeqCst) != expected_epoch {
            return Ok(());
        }
        let resting = if self.is_paused() {
            UltronState::Paused
        } else {
            UltronState::Standby
        };
        self.apply_hud_state_update(UiStateUpdate::new(resting, "", ""))
    }

    pub fn evaluate_voice_confirmation(
        &self,
        action_id: &str,
        samples_i16: &[i16],
    ) -> Result<bool, HostError> {
        let Some(verdict) = self.verify_strict_voiceprint(samples_i16)? else {
            return Ok(false);
        };
        if !verdict.passed {
            return self.finalize_voice_confirmation(action_id, verdict, None);
        }
        let transcript = match self.transcribe_audio_pcm16(samples_i16) {
            Ok(text) => text,
            Err(err) => {
                self.record_audit_event(AuditAppendRequest {
                    cmd_id: action_id.to_string(),
                    command_text: "[voice_confirmation_stt_failed]".to_string(),
                    voiceprint_status: VoiceprintAuditStatus::VerifiedStrict,
                    voiceprint_score: Some(f64::from(verdict.score)),
                    handled_by: "voiceprint_gate".to_string(),
                    action: "confirmation_gate".to_string(),
                    outcome: AuditOutcomeKind::Rejected,
                    reply_text: format!("Voice confirmation STT failed closed: {err}"),
                    error_code: Some("confirmation_stt_failed".to_string()),
                });
                return Ok(false);
            }
        };
        self.finalize_voice_confirmation(action_id, verdict, Some(&transcript))
    }

    pub fn evaluate_voice_confirmation_with_transcript(
        &self,
        action_id: &str,
        samples_i16: &[i16],
        transcript: Option<&str>,
    ) -> Result<bool, HostError> {
        let Some(verdict) = self.verify_strict_voiceprint(samples_i16)? else {
            return Ok(false);
        };
        self.finalize_voice_confirmation(action_id, verdict, transcript)
    }

    fn verify_strict_voiceprint(
        &self,
        samples_i16: &[i16],
    ) -> Result<Option<VerificationOutcome>, HostError> {
        let Some(gate) = self.voiceprint_gate() else {
            return Ok(None);
        };
        let outcome = gate.verify_command(samples_i16, VerificationTier::Strict);
        gate.release_on_standby();
        Ok(Some(outcome?))
    }

    fn transcribe_audio_pcm16(&self, samples_i16: &[i16]) -> Result<String, HostError> {
        if samples_i16.is_empty() {
            return Err(HostError::Audio(AudioError::InvalidPcm(
                "confirmation audio buffer is empty".to_string(),
            )));
        }
        let sender = self
            .session_sender
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone()
            .ok_or_else(|| {
                HostError::Protocol(
                    "IPC sender unavailable for voice confirmation STT".to_string(),
                )
            })?;

        let mut pcm_bytes = Vec::with_capacity(samples_i16.len() * 2);
        for &sample in samples_i16 {
            pcm_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let audio_base64 = base64::engine::general_purpose::STANDARD.encode(&pcm_bytes);
        let req_id = format!(
            "stt-{}",
            self.next_command_seq.fetch_add(1, Ordering::SeqCst)
        );
        let (tx, rx) = mpsc::channel();
        {
            let mut pending = self
                .pending_transcriptions
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            pending.insert(req_id.clone(), tx);
        }

        if let Err(err) = sender.send(&IpcOutbound::AudioTranscribe {
            id: req_id.clone(),
            audio_base64,
            encoding: AudioEncoding::PcmS16le,
            sample_rate: 16_000,
            channels: 1,
        }) {
            if let Ok(mut pending) = self.pending_transcriptions.lock() {
                pending.remove(&req_id);
            }
            return Err(err.into());
        }

        let wait_timeout = self
            .confirmation_engine()
            .active_pending_with_remaining()
            .map(|(_, rem)| rem.min(Duration::from_secs(10)))
            .unwrap_or(Duration::from_secs(10));

        let res = match rx.recv_timeout(wait_timeout) {
            Ok(outcome) => outcome?,
            Err(_) => {
                if let Ok(mut pending) = self.pending_transcriptions.lock() {
                    pending.remove(&req_id);
                }
                return Err(HostError::Protocol(
                    "voice confirmation STT timed out".to_string(),
                ));
            }
        };

        if res.error_code.is_some() || res.error.is_some() {
            let code = res.error_code.unwrap_or_else(|| "stt_error".to_string());
            let detail = res.error.unwrap_or_else(|| "STT error".to_string());
            return Err(HostError::Protocol(format!("{code}: {detail}")));
        }
        let text = res.text.trim().to_string();
        if text.is_empty() {
            return Err(HostError::Protocol(
                "voice confirmation STT returned empty transcript".to_string(),
            ));
        }
        Ok(text)
    }

    fn finalize_voice_confirmation(
        &self,
        action_id: &str,
        outcome: VerificationOutcome,
        transcript: Option<&str>,
    ) -> Result<bool, HostError> {
        if !outcome.passed {
            self.record_audit_event(AuditAppendRequest {
                cmd_id: action_id.to_string(),
                command_text: transcript.unwrap_or("[voice_confirmation]").to_string(),
                voiceprint_status: VoiceprintAuditStatus::Failed,
                voiceprint_score: Some(f64::from(outcome.score)),
                handled_by: "voiceprint_gate".to_string(),
                action: "confirmation_gate".to_string(),
                outcome: AuditOutcomeKind::Rejected,
                reply_text: "Strict Voiceprint check failed.".to_string(),
                error_code: None,
            });
            return Ok(false);
        }

        let Some(spoken) = transcript.map(str::trim).filter(|s| !s.is_empty()) else {
            self.record_audit_event(AuditAppendRequest {
                cmd_id: action_id.to_string(),
                command_text: "[voice_confirmation_missing_transcript]".to_string(),
                voiceprint_status: VoiceprintAuditStatus::VerifiedStrict,
                voiceprint_score: Some(f64::from(outcome.score)),
                handled_by: "voiceprint_gate".to_string(),
                action: "confirmation_gate".to_string(),
                outcome: AuditOutcomeKind::Rejected,
                reply_text: "Voice confirmation failed closed: missing spoken confirmation phrase."
                    .to_string(),
                error_code: Some("confirmation_stt_missing".to_string()),
            });
            return Ok(false);
        };

        let is_step_limit = self
            .confirmation_engine()
            .active_pending()
            .is_some_and(|p| p.action_id == action_id && p.prompt_kind.as_deref() == Some("step_limit"));
        let intent = if is_step_limit {
            crate::safety::confirmation::classify_spoken_step_limit_intent(spoken)
        } else {
            classify_spoken_confirmation_intent(spoken)
        };
        match intent {
            SpokenConfirmationIntent::Reject => {
                self.record_audit_event(AuditAppendRequest {
                    cmd_id: action_id.to_string(),
                    command_text: spoken.to_string(),
                    voiceprint_status: VoiceprintAuditStatus::VerifiedStrict,
                    voiceprint_score: Some(f64::from(outcome.score)),
                    handled_by: "voiceprint_gate".to_string(),
                    action: "confirmation_gate".to_string(),
                    outcome: AuditOutcomeKind::Rejected,
                    reply_text: "Confirmation rejected by voice.".to_string(),
                    error_code: Some("confirmation_rejected".to_string()),
                });
                let _ = self
                    .confirmation_engine()
                    .submit_strict_voice(Some(action_id), true, true);
                return Ok(false);
            }
            SpokenConfirmationIntent::Ambiguous => {
                self.record_audit_event(AuditAppendRequest {
                    cmd_id: action_id.to_string(),
                    command_text: spoken.to_string(),
                    voiceprint_status: VoiceprintAuditStatus::VerifiedStrict,
                    voiceprint_score: Some(f64::from(outcome.score)),
                    handled_by: "voiceprint_gate".to_string(),
                    action: "confirmation_gate".to_string(),
                    outcome: AuditOutcomeKind::Rejected,
                    reply_text:
                        "Spoken confirmation phrase was ambiguous; keeping confirmation gate active."
                            .to_string(),
                    error_code: Some("confirmation_intent_ambiguous".to_string()),
                });
                return Ok(false);
            }
            SpokenConfirmationIntent::Confirm => {}
        }

        let _ = self
            .confirmation_engine()
            .submit_strict_voice(Some(action_id), true, false);
        Ok(true)
    }

    fn audio_capture_controller(&self) -> Arc<dyn AudioCaptureController> {
        self.audio_capture
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| Arc::new(NoopAudioCaptureController))
    }

    pub fn ensure_confirmation_window(&self, duration: Duration) -> Result<(), HostError> {
        // Never reopen the confirmation mic while an abort is active or an announcement
        // is still playing (prevents CaptureDiscarded/FollowUpExpired from causing self-echo).
        if self.is_aborted() || self.confirmation_announcer().is_announcing() {
            return Ok(());
        }
        self.audio_capture_controller()
            .ensure_confirmation_window(duration)
            .map_err(HostError::from)
    }

    pub fn interrupt_if_command_active(&self) -> Result<(), HostError> {
        let _ = self.audio_output.stop();
        if self.confirmation_engine().active_pending().is_some() {
            return Ok(());
        }
        if self.command_gate.try_lock().is_ok() {
            return Ok(());
        }
        self.send_abort_signal()
    }

    fn clear_abort_flag(&self) -> Result<(), HostError> {
        let mut flag = self
            .abort_signal
            .0
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        *flag = false;
        if let Some(executor) = self.os_executor() {
            executor.prepare_for_new_command();
        }
        Ok(())
    }

    pub fn begin_voice_listening_and_prewarm(&self, detail: &str) -> Result<(), HostError> {
        if self.confirmation_engine().active_pending().is_some() {
            return Ok(());
        }
        let _cmd_guard = self
            .command_gate
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        self.clear_abort_flag()?;
        self.apply_hud_state_update(UiStateUpdate::new(UltronState::Listening, "", detail))?;
        if let Err(err) = self.ensure_connected() {
            if self.is_aborted() {
                return Ok(());
            }
            return Err(err);
        }
        if self.is_aborted() {
            return Ok(());
        }
        self.sync_existing_session()
    }

    pub fn cancel_voice_listening(&self) -> Result<(), HostError> {
        if self.confirmation_engine().active_pending().is_some() {
            return Ok(());
        }
        let _cmd_guard = self
            .command_gate
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        self.reset_to_resting_state()
    }

    pub fn set_initial_paused(&self, paused: bool) -> Result<(), HostError> {
        let _pause_guard = self
            .pause_gate
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        self.paused.store(paused, Ordering::SeqCst);
        self.reset_to_resting_state()
    }

    pub fn sync_paused_state(&self, paused: bool) -> Result<(), HostError> {
        self.set_initial_paused(paused)
    }

    pub fn current_state(&self) -> UiStateUpdate {
        self.latest_state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| UiStateUpdate::new(UltronState::Standby, "", ""))
    }

    pub fn is_sidecar_running(&self) -> bool {
        self.sidecar
            .lock()
            .map(|mut guard| guard.is_running())
            .unwrap_or(false)
    }

    pub fn issue_command(&self, text: &str) -> Result<CommandResult, HostError> {
        let text = text.to_string();
        self.execute_with_session(|cmd_id| IpcOutbound::CommandExecute {
            id: cmd_id.to_string(),
            text,
        })
    }

    fn infer_audio_voiceprint_status(&self, score: f32) -> VoiceprintAuditStatus {
        let Some(gate) = self.voiceprint_gate() else {
            return VoiceprintAuditStatus::Unknown;
        };
        let snap = gate.snapshot();
        if !gate.can_use_wake_word() {
            return VoiceprintAuditStatus::Unenrolled;
        }
        if score >= snap.strict_threshold {
            VoiceprintAuditStatus::VerifiedStrict
        } else if score >= snap.standard_threshold {
            VoiceprintAuditStatus::VerifiedStandard
        } else {
            VoiceprintAuditStatus::Failed
        }
    }

    pub fn issue_audio_command(&self, audio: PostVadAudioBuffer) -> Result<CommandResult, HostError> {
        self.issue_audio_command_with_context(audio, None, None)
    }

    pub fn issue_audio_command_with_context(
        &self,
        audio: PostVadAudioBuffer,
        voiceprint_status: Option<VoiceprintAuditStatus>,
        is_follow_up: Option<bool>,
    ) -> Result<CommandResult, HostError> {
        let audio_base64 = base64::engine::general_purpose::STANDARD.encode(&audio.pcm_s16le);
        let sample_rate = audio.sample_rate;
        let channels = audio.channels;
        let voiceprint_score = audio.voiceprint_score;
        let vp_status = Some(
            voiceprint_status.unwrap_or_else(|| self.infer_audio_voiceprint_status(voiceprint_score)),
        );
        self.execute_with_session(|cmd_id| IpcOutbound::AudioCommandStream {
            id: cmd_id.to_string(),
            audio_base64,
            encoding: AudioEncoding::PcmS16le,
            sample_rate,
            channels,
            voiceprint_score,
            voiceprint_status: vp_status,
            is_follow_up,
        })
    }

    fn execute_with_session(
        &self,
        make_outbound: impl FnOnce(&str) -> IpcOutbound,
    ) -> Result<CommandResult, HostError> {
        let result = {
            let _cmd_guard = self
                .command_gate
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;

            self.clear_abort_flag()?;

            if let Err(err) = self.ensure_connected() {
                let _ = self.reset_to_resting_state();
                return Err(err);
            }

            let cmd_id = format!(
                "cmd-{}",
                self.next_command_seq.fetch_add(1, Ordering::SeqCst)
            );
            let sender = self
                .session_sender
                .lock()
                .map_err(|_| HostError::LockPoisoned)?
                .clone()
                .ok_or_else(|| HostError::Protocol("IPC sender unavailable".to_string()))?;
            let mut receiver = self
                .session_receiver
                .lock()
                .map_err(|_| HostError::LockPoisoned)?
                .take()
                .ok_or_else(|| HostError::Protocol("IPC receiver unavailable".to_string()))?;

            match self.prepare_session_and_sync(&*sender, &mut *receiver) {
                Ok(SessionSyncOutcome::SidecarClosed) => {
                    self.clear_session();
                    let _ = self.reset_to_resting_state();
                    return Err(HostError::Protocol(
                        "sidecar closed before preparing session".to_string(),
                    ));
                }
                Ok(SessionSyncOutcome::Synced) => {}
                Err(err) => {
                    self.clear_session();
                    let _ = self.reset_to_resting_state();
                    return Err(err);
                }
            }

            if self.is_aborted() {
                if let Ok(mut rx_guard) = self.session_receiver.lock() {
                    *rx_guard = Some(receiver);
                }
                if let Ok(mut sc) = self.sidecar.lock() {
                    sc.touch();
                }
                self.reset_to_resting_state()?;
                return Ok(CommandResult {
                    id: cmd_id,
                    handled_by: "fast_path".to_string(),
                    action: "abort".to_string(),
                    language: "en".to_string(),
                    reply: "Stopped.".to_string(),
                    aborted: true,
                    tool_name: None,
                    tool_arguments: None,
                    tool_tier: None,
                    slot_used: None,
                    error_code: None,
                    transcript: None,
                    tts_engine: None,
                    tts_fallback_used: None,
                    needs_follow_up: false,
                    chosen_target: None,
                });
            }

            let outbound = make_outbound(&cmd_id);
            let outcome = self.run_command_session(&*sender, &mut *receiver, &cmd_id, outbound);
            match outcome {
                Ok((result, mut eof)) => {
                    if !eof && self.pending_abort_acks.load(Ordering::SeqCst) > 0 {
                        eof = !drain_pending_abort_acks(&mut *receiver, &self.pending_abort_acks);
                    }
                    if !eof {
                        if let Ok(mut rx_guard) = self.session_receiver.lock() {
                            *rx_guard = Some(receiver);
                        }
                    } else {
                        self.clear_session();
                    }
                    if let Ok(mut sc) = self.sidecar.lock() {
                        sc.touch();
                    }
                    Ok(result)
                }
                Err(err) => {
                    self.clear_session();
                    let _ = self.reset_to_resting_state();
                    Err(err)
                }
            }
        };

        if self.pending_abort_acks.load(Ordering::SeqCst) > 0 {
            if let Ok(_cmd_guard) = self.command_gate.try_lock() {
                self.drain_idle_abort_acks();
            }
        }

        result
    }

    fn has_warm_sidecar_sender(&self) -> bool {
        self.session_sender
            .lock()
            .is_ok_and(|guard| guard.is_some())
    }

    /// Synthesizes a Confirmation Gate announcement via the warm Sidecar's local offline
    /// Piper TTS without ever cold-spawning Python. Returns `None` if cold or unavailable.
    fn synthesize_confirmation_wav(&self, text: &str, language: &str) -> Option<Vec<u8>> {
        let sender = self.session_sender.lock().ok()?.clone()?;
        let req_id = format!(
            "tts-confirm-{}",
            self.next_command_seq.fetch_add(1, Ordering::SeqCst)
        );
        let (tx, rx) = mpsc::channel();
        {
            let mut pending = self.pending_syntheses.lock().ok()?;
            pending.insert(req_id.clone(), tx);
        }
        if sender
            .send(&IpcOutbound::AudioSynthesize {
                id: req_id.clone(),
                text: text.to_string(),
                language: language.to_string(),
                force_local_piper: true,
            })
            .is_err()
        {
            if let Ok(mut pending) = self.pending_syntheses.lock() {
                pending.remove(&req_id);
            }
            return None;
        }
        let res = match rx.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(payload)) => payload,
            _ => {
                if let Ok(mut pending) = self.pending_syntheses.lock() {
                    pending.remove(&req_id);
                }
                return None;
            }
        };
        if res.error_code.is_some() || res.audio_base64.trim().is_empty() {
            return None;
        }
        base64::engine::general_purpose::STANDARD
            .decode(res.audio_base64.trim())
            .ok()
    }

    fn format_confirmation_announcement(pending: &PendingConfirmation) -> (String, &'static str) {
        let has_arabic = pending
            .action_label
            .chars()
            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
        if has_arabic {
            (format!("تأكيد الإجراء: {}", pending.action_label), "ar")
        } else {
            (format!("Confirm action: {}", pending.action_label), "en")
        }
    }

    fn present_confirmation_prompt(
        &self,
        transcript: &str,
        announcer: &Arc<dyn ConfirmationAnnouncer>,
        pending: &PendingConfirmation,
    ) {
        if self.is_aborted() {
            return;
        }
        let _ = self.apply_hud_state_update(UiStateUpdate::confirming(
            transcript.to_string(),
            if pending.prompt_kind.as_deref() == Some("step_limit") {
                pending.action_label.clone()
            } else {
                format!("Confirm action: {}", pending.action_label)
            },
            pending.clone(),
        ));
        if self.is_aborted() {
            return;
        }

        // Prefer local offline Piper TTS when the Sidecar is already warm (ADR-0008),
        // playing through AudioOutputAdapter so abort/Kill Switch cuts it off immediately.
        // Fall back to ProcessConfirmationAnnouncer (/usr/bin/say) if cold or unavailable.
        if self.has_warm_sidecar_sender() && announcer.prefers_piper_tts() {
            let (prompt_text, lang) = Self::format_confirmation_announcement(pending);
            if let Some(wav_bytes) = self.synthesize_confirmation_wav(&prompt_text, lang) {
                if self.is_aborted() {
                    return;
                }
                let waiter_output = self.audio_output.clone();
                let waiter_engine = self.confirmation_engine();
                let waiter_capture = self.audio_capture_controller();
                let waiter_abort = self.abort_signal.clone();
                let waiter_paused = self.paused.clone();
                let waiter_capture_gate = self.capture_state_gate.clone();
                let waiter_announcer = announcer.clone();
                let waiter_pending = pending.clone();
                let pending_id = pending.action_id.clone();
                if std::thread::Builder::new()
                    .name("ultron-confirm-piper".to_string())
                    .spawn(move || {
                        if waiter_abort.0.lock().is_ok_and(|flag| *flag)
                            || waiter_paused.load(Ordering::SeqCst)
                        {
                            return;
                        }
                        if waiter_output.play_wav(&wav_bytes).is_err() {
                            if waiter_abort.0.lock().is_ok_and(|flag| *flag)
                                || waiter_paused.load(Ordering::SeqCst)
                            {
                                return;
                            }
                            waiter_announcer.announce(&waiter_pending);
                            if waiter_announcer.blocks_mic_until_done() {
                                let _ = waiter_announcer.wait_until_done();
                            }
                        }
                        let Ok(_capture_guard) = waiter_capture_gate.lock() else {
                            return;
                        };
                        if waiter_abort.0.lock().is_ok_and(|flag| *flag)
                            || waiter_paused.load(Ordering::SeqCst)
                        {
                            return;
                        }
                        if let Some((active, remaining)) =
                            waiter_engine.active_pending_with_remaining()
                        {
                            if active.action_id == pending_id && !remaining.is_zero() {
                                let _ = waiter_capture.begin_confirmation_window(remaining);
                            }
                        }
                    })
                    .is_ok()
                {
                    return;
                }
            }
            if self.is_aborted() {
                return;
            }
        }

        announcer.announce(pending);
        if announcer.blocks_mic_until_done() {
            let waiter_announcer = announcer.clone();
            let waiter_engine = self.confirmation_engine();
            let waiter_capture = self.audio_capture_controller();
            let waiter_abort = self.abort_signal.clone();
            let waiter_paused = self.paused.clone();
            let waiter_capture_gate = self.capture_state_gate.clone();
            let pending_id = pending.action_id.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("ultron-confirm-listen".to_string())
                .spawn(move || {
                    if !waiter_announcer.wait_until_done() {
                        return;
                    }
                    let Ok(_capture_guard) = waiter_capture_gate.lock() else {
                        return;
                    };
                    if waiter_abort.0.lock().is_ok_and(|flag| *flag) {
                        return;
                    }
                    if waiter_paused.load(Ordering::SeqCst) {
                        return;
                    }
                    let Some((active, remaining)) = waiter_engine.active_pending_with_remaining()
                    else {
                        return;
                    };
                    if active.action_id != pending_id || remaining.is_zero() {
                        return;
                    }
                    let _ = waiter_capture.begin_confirmation_window(remaining);
                })
            {
                eprintln!("[ultron] failed to spawn confirmation listener thread: {err}");
            }
        } else {
            if let Ok(_capture_guard) = self.capture_state_gate.lock() {
                if !self.is_aborted() && !self.is_paused() {
                    let _ = self
                        .audio_capture_controller()
                        .begin_confirmation_window(Duration::from_millis(pending.timeout_ms));
                }
            }
        }
    }

    fn execute_allowed_tool(
        &self,
        req: &OsToolRequest,
        session: &mut ToolSessionState,
        confirmed_by: Option<ConfirmationChannel>,
        touch_id_verified: Option<bool>,
    ) -> OsToolResponse {
        if self.is_aborted() {
            session.cancelled = true;
            let summary = if req.is_arabic() {
                format!("تم إيقاف '{}' قبل التنفيذ.", req.action_label)
            } else {
                format!("Aborted '{}' before execution.", req.action_label)
            };
            return session.response(req, OsToolStatus::Rejected, summary, None, None, None);
        }
        match self.tool_executor().execute_outcome(req) {
            Ok(ToolExecutionOutcome::Executed(step_summary)) => {
                session.completed_steps.push(step_summary.clone());
                session.response(
                    req,
                    OsToolStatus::Executed,
                    step_summary,
                    None,
                    confirmed_by,
                    touch_id_verified,
                )
            }
            Ok(ToolExecutionOutcome::ExecutedWithData { summary, data }) => {
                let mut resp = session.response(
                    req,
                    OsToolStatus::Executed,
                    summary,
                    None,
                    confirmed_by,
                    touch_id_verified,
                );
                resp.data = Some(data);
                resp
            }
            Ok(ToolExecutionOutcome::Ambiguous(ambiguous)) => {
                session.ambiguous_response(req, ambiguous)
            }
            Err(err) => {
                session.cancelled = true;
                let completed = session.completed_label_localized(req.is_arabic());
                let summary = if req.is_arabic() {
                    format!(
                        "فشل تنفيذ '{}': {err}. ما اكتمل قبل التوقف: {completed}",
                        req.action_label
                    )
                } else {
                    format!(
                        "Tool '{}' failed: {err}. Completed before stopping: {completed}",
                        req.action_label
                    )
                };
                session.response(
                    req,
                    OsToolStatus::Error,
                    summary,
                    None,
                    confirmed_by,
                    touch_id_verified,
                )
            }
        }
    }

    fn handle_tool_request(
        &self,
        req: &OsToolRequest,
        session: &mut ToolSessionState,
    ) -> Result<OsToolResponse, HostError> {
        let ar = req.is_arabic();
        if session.cancelled || self.is_aborted() {
            let completed = session.completed_label_localized(ar);
            let summary = if ar {
                format!(
                    "تم إلغاء '{}' (توقفت الخطوات المتبقية). ما اكتمل قبل التوقف: {completed}",
                    req.action_label
                )
            } else {
                format!(
                    "Cancelled '{}' (remaining steps halted). Completed before stopping: {completed}",
                    req.action_label
                )
            };
            return Ok(session.response(req, OsToolStatus::Rejected, summary, None, None, None));
        }

        let safety = match self.settings.as_ref() {
            Some(mgr) => mgr.get_safety_settings()?,
            None => SafetySettingsSnapshot::default(),
        };
        let op_lower = req
            .effective_operation()
            .unwrap_or_default()
            .to_lowercase();
        let is_step_limit_prompt = req.tool_name.trim().eq_ignore_ascii_case("computer_use")
            && op_lower == "confirm_step_limit";
        let mut effective_label = req.action_label.clone();

        if is_step_limit_prompt {
            let additional_steps = req
                .arguments
                .as_ref()
                .and_then(|a| a.get("additional_steps"))
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(safety.computer_use_step_limit);
            let steps_completed = req
                .arguments
                .as_ref()
                .and_then(|a| a.get("steps_completed"))
                .and_then(|v| v.as_u64())
                .unwrap_or(u64::from(additional_steps));
            if effective_label.trim().is_empty() {
                effective_label = if ar {
                    format!(
                        "هل تريد متابعة التحكم بالشاشة لـ {additional_steps} خطوة إضافية؟ (تم تنفيذ {steps_completed} خطوة)"
                    )
                } else {
                    format!(
                        "Continue Computer Use for another {additional_steps} steps? ({steps_completed} steps completed)"
                    )
                };
            }
            let reason = if ar {
                format!("تم الوصول إلى حد الخطوات ({steps_completed}).")
            } else {
                format!("Reached Step Limit ({steps_completed} steps).")
            };
            let transcript = self.current_state().transcript;
            let announcer = self.confirmation_announcer();
            let gate_outcome = self.confirmation_engine().await_step_limit_decision(
                &effective_label,
                &reason,
                additional_steps,
                ar,
                |pending| {
                    self.present_confirmation_prompt(&transcript, &announcer, pending);
                },
            );
            return Ok(match gate_outcome {
                GateOutcome::Confirmed { channel, .. } => {
                    announcer.stop();
                    self.audio_capture_controller().abort_capture();
                    if self.is_aborted() {
                        session.cancelled = true;
                        let summary = if ar {
                            format!("تم إيقاف التحكم بالشاشة بعد {steps_completed} خطوة.")
                        } else {
                            format!("Aborted Computer Use after {steps_completed} steps.")
                        };
                        return Ok(session.response(
                            req,
                            OsToolStatus::Rejected,
                            summary,
                            None,
                            None,
                            None,
                        ));
                    }
                    let _ = self.apply_hud_state_update(UiStateUpdate::new(
                        UltronState::Acting,
                        transcript,
                        effective_label.clone(),
                    ));
                    let summary = if ar {
                        format!("تمت الموافقة على متابعة التحكم بالشاشة لـ {additional_steps} خطوة إضافية.")
                    } else {
                        format!("Approved continuing Computer Use for another {additional_steps} steps.")
                    };
                    session.response(
                        req,
                        OsToolStatus::Executed,
                        summary,
                        None,
                        Some(channel),
                        Some(false),
                    )
                }
                GateOutcome::TimedOut { .. } => {
                    announcer.stop();
                    self.audio_capture_controller().abort_capture();
                    session.cancelled = true;
                    let summary = if ar {
                        format!("انتهت مهلة السؤال عند حد الخطوات ({steps_completed}).")
                    } else {
                        format!("Step Limit prompt timed out after {steps_completed} steps.")
                    };
                    session.response(req, OsToolStatus::TimedOut, summary, None, None, None)
                }
                GateOutcome::Rejected { .. }
                | GateOutcome::SafeAllowed
                | GateOutcome::CategoryLocked { .. } => {
                    announcer.stop();
                    self.audio_capture_controller().abort_capture();
                    session.cancelled = true;
                    let summary = if ar {
                        format!("تم إيقاف التحكم بالشاشة بعد {steps_completed} خطوة.")
                    } else {
                        format!("Stopped Computer Use after {steps_completed} steps.")
                    };
                    session.response(req, OsToolStatus::Rejected, summary, None, None, None)
                }
            });
        }

        let target = match self.tool_executor().resolve_action_target(req) {
            Ok(Some(resolved)) => {
                if let SensitiveActionTarget::ComputerUseClick {
                    ref element_label,
                    ref element_role,
                } = resolved
                {
                    if !element_label.trim().is_empty() {
                        effective_label = format!("Click {element_role} '{element_label}'");
                    }
                }
                resolved
            }
            Ok(None) => req.to_action_target(),
            Err(err) => {
                session.cancelled = true;
                let completed = session.completed_label_localized(ar);
                let summary = if ar {
                    format!(
                        "فشل التحقق من هدف '{}': {err}. ما اكتمل قبل التوقف: {completed}",
                        req.action_label
                    )
                } else {
                    format!(
                        "Could not verify target for '{}': {err}. Completed before stopping: {completed}",
                        req.action_label
                    )
                };
                return Ok(session.response(
                    req,
                    OsToolStatus::Error,
                    summary,
                    None,
                    None,
                    None,
                ));
            }
        };
        let arguments_context = format_request_arguments_context(req.arguments.as_ref());
        if let ActionRisk::Sensitive { category, reason } = classify_action_risk_with_custom_keywords(
            &target,
            &effective_label,
            arguments_context.as_deref(),
            &safety.custom_sensitive_keywords,
        ) {
            if safety.category_locks.is_locked(category) {
                return Ok(session.category_locked_response(req, category, &reason));
            }
            match self.tool_executor().prepare_sensitive_target(req) {
                Ok(Some(PreparedSensitiveTarget::Ambiguous(ambiguous))) => {
                    return Ok(session.ambiguous_response(req, ambiguous));
                }
                Ok(Some(PreparedSensitiveTarget::Ready { confirmation_label })) => {
                    if !confirmation_label.trim().is_empty() {
                        effective_label = confirmation_label;
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    session.cancelled = true;
                    let completed = session.completed_label_localized(ar);
                    let summary = if ar {
                        format!(
                            "فشل تنفيذ '{}': {err}. ما اكتمل قبل التوقف: {completed}",
                            req.action_label
                        )
                    } else {
                        format!(
                            "Tool '{}' failed: {err}. Completed before stopping: {completed}",
                            req.action_label
                        )
                    };
                    return Ok(session.response(
                        req,
                        OsToolStatus::Error,
                        summary,
                        None,
                        None,
                        None,
                    ));
                }
            }
        }

        let transcript = self.current_state().transcript;
        let announcer = self.confirmation_announcer();
        let gate_outcome = self
            .confirmation_engine()
            .evaluate_and_wait_with_custom_keywords(
                &target,
                &effective_label,
                &safety.category_locks,
                safety.touch_id_enabled,
                CustomKeywordFilter {
                    keywords: &safety.custom_sensitive_keywords,
                    extra_context: arguments_context.as_deref(),
                },
                |pending| {
                    self.present_confirmation_prompt(&transcript, &announcer, pending);
                },
        );

        match gate_outcome {
            GateOutcome::SafeAllowed => {
                Ok(self.execute_allowed_tool(req, session, None, None))
            }
            GateOutcome::CategoryLocked { category, reason } => {
                Ok(session.category_locked_response(req, category, &reason))
            }
            GateOutcome::Confirmed {
                channel,
                touch_id_verified,
                ..
            } => {
                announcer.stop();
                self.audio_capture_controller().abort_capture();
                if self.is_aborted() {
                    session.cancelled = true;
                    let completed = session.completed_label_localized(ar);
                    let summary = if ar {
                        format!(
                            "تم إيقاف '{}' قبل التنفيذ. ما اكتمل قبل التوقف: {completed}",
                            effective_label
                        )
                    } else {
                        format!(
                            "Aborted '{}' before execution. Completed before stopping: {completed}",
                            effective_label
                        )
                    };
                    return Ok(session.response(
                        req,
                        OsToolStatus::Rejected,
                        summary,
                        None,
                        None,
                        None,
                    ));
                }
                let _ = self.apply_hud_state_update(UiStateUpdate::new(
                    UltronState::Acting,
                    transcript,
                    effective_label.clone(),
                ));
                Ok(self.execute_allowed_tool(
                    req,
                    session,
                    Some(channel),
                    Some(touch_id_verified),
                ))
            }
            GateOutcome::TimedOut { .. } => {
                announcer.stop();
                self.audio_capture_controller().abort_capture();
                session.cancelled = true;
                if !self.is_aborted() {
                    let _ = self.apply_hud_state_update(UiStateUpdate::new(
                        UltronState::Acting,
                        transcript,
                        "Confirmation timed out; remaining steps cancelled.",
                    ));
                }
                let completed = session.completed_label_localized(ar);
                let summary = if ar {
                    format!(
                        "انتهت مهلة تأكيد '{}'؛ تم إلغاء الخطوات المتبقية. ما اكتمل قبل التوقف: {completed}",
                        effective_label
                    )
                } else {
                    format!(
                        "Confirmation timed out for '{}'; cancelled remaining steps. Completed before stopping: {completed}",
                        effective_label
                    )
                };
                Ok(session.response(req, OsToolStatus::TimedOut, summary, None, None, None))
            }
            GateOutcome::Rejected { reason, .. } => {
                announcer.stop();
                self.audio_capture_controller().abort_capture();
                session.cancelled = true;
                if !self.is_aborted() {
                    let _ = self.apply_hud_state_update(UiStateUpdate::new(
                        UltronState::Acting,
                        transcript,
                        "Confirmation cancelled; remaining steps halted.",
                    ));
                }
                let completed = session.completed_label_localized(ar);
                let summary = if ar {
                    format!(
                        "تم إلغاء '{}'. ما اكتمل قبل التوقف: {completed}",
                        effective_label
                    )
                } else {
                    format!(
                        "Cancelled '{}' ({reason}); cancelled remaining steps. Completed before stopping: {completed}",
                        effective_label
                    )
                };
                Ok(session.response(req, OsToolStatus::Rejected, summary, None, None, None))
            }
        }
    }

    fn run_command_session(
        &self,
        sender: &dyn IpcSender,
        receiver: &mut dyn IpcReceiver,
        cmd_id: &str,
        outbound: IpcOutbound,
    ) -> Result<(CommandResult, bool), HostError> {
        sender.send(&outbound)?;

        let mut command_result: Option<CommandResult> = None;
        let mut audio_reply: Option<AudioReplyPayload> = None;
        let mut saw_resting_state = false;
        let mut eof = false;
        let mut tool_session = ToolSessionState::default();

        loop {
            let Some(msg) = receiver.recv()? else {
                eof = true;
                break;
            };

            match msg {
                IpcInbound::ConfigSynced
                | IpcInbound::AudioTranscribeResult(_)
                | IpcInbound::AudioSynthesizeResult(_)
                | IpcInbound::AuditQueryResult(_)
                | IpcInbound::AuditPurgeResult(_)
                | IpcInbound::AuditAppendResult(_)
                | IpcInbound::AuditError(_) => continue,
                IpcInbound::UiStateUpdate(update) => {
                    if update.state.is_active() {
                        if !self.is_aborted() {
                            self.apply_hud_state_update(update)?;
                        }
                    } else {
                        saw_resting_state = true;
                        if command_result.is_some() {
                            break;
                        }
                    }
                }
                IpcInbound::AudioReply(payload) => {
                    if payload.id == cmd_id {
                        audio_reply = Some(payload);
                    }
                }
                IpcInbound::OsToolRequest(req) => {
                    let response = self.handle_tool_request(&req, &mut tool_session)?;
                    sender.send(&IpcOutbound::OsToolResponse(response))?;
                }
                IpcInbound::CommandResult(result) => {
                    if result.id == cmd_id {
                        command_result = Some(result);
                    } else if result.aborted {
                        decrement_pending_abort_ack(&self.pending_abort_acks);
                        if self.is_aborted() && command_result.is_none() {
                            command_result = Some(result);
                        }
                    }
                    if command_result.is_some() && saw_resting_state {
                        break;
                    }
                }
            }
        }

        let result = command_result.ok_or_else(|| {
            HostError::Protocol(format!("sidecar closed before completing {cmd_id}"))
        })?;

        let report_confirmation_outcome = result.error_code.as_deref().is_some_and(|code| {
            code == "confirmation_timed_out" || code == "confirmation_rejected"
        });
        let should_present_reply =
            !self.is_aborted() && (!result.aborted || report_confirmation_outcome);
        let mut reply_spoken = false;
        if let Some(reply) = audio_reply {
            if should_present_reply {
                if let Ok(wav_bytes) =
                    base64::engine::general_purpose::STANDARD.decode(reply.audio_base64.trim())
                {
                    // Playback failures must not discard an already-succeeded CommandResult.
                    if self.audio_output.play_wav(&wav_bytes).is_ok() {
                        reply_spoken = true;
                    }
                }
            }
        } else if should_present_reply && self.standby_linger > Duration::ZERO {
            self.wait_interruptible_linger(self.standby_linger);
        }

        let wake_word_enrolled = self
            .voiceprint_gate()
            .is_some_and(|gate| gate.can_use_wake_word());
        if (reply_spoken || result.needs_follow_up)
            && !result.aborted
            && result.action != "abort"
            && !self.is_aborted()
            && !self.is_paused()
            && wake_word_enrolled
            && self
                .audio_capture_controller()
                .begin_follow_up_window()
                .is_ok()
        {
            self.apply_hud_state_update(UiStateUpdate::new(
                UltronState::Listening,
                "",
                "Follow-up listening...",
            ))?;
        } else {
            self.reset_to_resting_state()?;
        }

        Ok((result, eof))
    }

    pub fn toggle_pause(&self) -> Result<UltronState, HostError> {
        let _pause_guard = self
            .pause_gate
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;
        let entering_pause = !self.paused.load(Ordering::SeqCst);
        {
            let _capture_guard = self
                .capture_state_gate
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            let capture = self.audio_capture_controller();
            capture.set_paused(entering_pause)?;
            self.paused.store(entering_pause, Ordering::SeqCst);
        }
        if entering_pause {
            self.send_abort_signal_with_reason(AbortReason::HostAbort.as_str(), true)?;
        }
        self.reset_to_resting_state()?;
        Ok(if entering_pause {
            UltronState::Paused
        } else {
            UltronState::Standby
        })
    }

    pub fn abort(&self) -> Result<(), HostError> {
        self.abort_with_reason(AbortReason::HostAbort)
    }

    fn send_abort_signal(&self) -> Result<(), HostError> {
        self.send_abort_signal_with_reason(AbortReason::HostAbort.as_str(), false)
    }

    fn send_abort_signal_with_reason(
        &self,
        reason: &str,
        cancel_gate_and_capture: bool,
    ) -> Result<(), HostError> {
        if let Some(executor) = self.os_executor() {
            executor.halt();
        }
        // Set abort_signal BEFORE stopping audio/announcer or cancelling the pending
        // Confirmation Gate so a concurrently waking Touch ID prompt observes is_aborted() immediately.
        {
            let mut flag = self
                .abort_signal
                .0
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            *flag = true;
            self.abort_signal.1.notify_all();
        }
        let _ = self.audio_output.stop();
        self.confirmation_announcer().stop();
        fail_pending_syntheses(
            &self.pending_syntheses,
            &HostError::Protocol("aborted".to_string()),
        );
        if cancel_gate_and_capture {
            let _capture_guard = self
                .capture_state_gate
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            self.confirmation_engine().cancel_active(reason);
            self.audio_capture_controller().abort_capture();
        }

        let sender = self
            .session_sender
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone();

        if let Some(sender) = sender {
            let abort_id = format!(
                "abort-{}",
                self.next_command_seq.fetch_add(1, Ordering::SeqCst)
            );
            if sender
                .send(&IpcOutbound::SecurityAbort {
                    id: abort_id,
                    reason: reason.to_string(),
                })
                .is_ok()
            {
                self.pending_abort_acks.fetch_add(1, Ordering::SeqCst);
            }

            // If no command holds command_gate, drain the abort ack frames immediately
            // so the socket stays clean for the next command.
            if let Ok(_cmd_guard) = self.command_gate.try_lock() {
                self.drain_idle_abort_acks();
            }
        }
        Ok(())
    }

    fn drain_idle_abort_acks(&self) {
        let mut clear = false;
        if let Ok(mut rx_guard) = self.session_receiver.lock() {
            if let Some(receiver) = rx_guard.as_mut() {
                clear = !drain_pending_abort_acks(&mut **receiver, &self.pending_abort_acks);
            }
        }
        if clear {
            self.clear_session();
        }
    }

    pub fn tick_idle_ttl(&self) -> Result<bool, HostError> {
        let Ok(_cmd_guard) = self.command_gate.try_lock() else {
            return Ok(false);
        };
        let evicted = self
            .sidecar
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .evict_if_idle()?;
        if evicted {
            self.clear_session();
        }
        Ok(evicted)
    }

    pub fn shutdown(&self) -> Result<(), HostError> {
        let _ = self.audio_capture_controller().set_paused(true);
        let _ = self.audio_output.stop();
        self.confirmation_announcer().stop();
        fail_pending_syntheses(
            &self.pending_syntheses,
            &HostError::Protocol("aborted".to_string()),
        );
        if let Ok(mut flag) = self.abort_signal.0.lock() {
            *flag = true;
            self.abort_signal.1.notify_all();
        }
        self.clear_session();
        let hud_res = self.reset_to_resting_state();
        let sidecar_res = self
            .sidecar
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .shutdown()
            .map_err(HostError::from);
        hud_res.and(sidecar_res)
    }

    pub fn sync_settings_if_connected(&self) -> Result<(), HostError> {
        let Ok(_cmd_guard) = self.command_gate.try_lock() else {
            return Ok(());
        };
        self.sync_existing_session()
    }

    fn sync_existing_session(&self) -> Result<(), HostError> {
        let Some(sender) = self
            .session_sender
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone()
        else {
            return Ok(());
        };
        let Some(mut receiver) = self
            .session_receiver
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .take()
        else {
            return Ok(());
        };

        match self.prepare_session_and_sync(&*sender, &mut *receiver) {
            Ok(SessionSyncOutcome::Synced) => {
                if let Ok(mut rx_guard) = self.session_receiver.lock() {
                    *rx_guard = Some(receiver);
                }
                if let Ok(mut sc) = self.sidecar.lock() {
                    sc.touch();
                }
                Ok(())
            }
            Ok(SessionSyncOutcome::SidecarClosed) => {
                self.clear_session();
                Ok(())
            }
            Err(err) => {
                self.clear_session();
                Err(err)
            }
        }
    }

    fn prepare_session_and_sync(
        &self,
        sender: &dyn IpcSender,
        receiver: &mut dyn IpcReceiver,
    ) -> Result<SessionSyncOutcome, HostError> {
        if self.pending_abort_acks.load(Ordering::SeqCst) > 0
            && !drain_pending_abort_acks(receiver, &self.pending_abort_acks)
        {
            return Ok(SessionSyncOutcome::SidecarClosed);
        }

        let Some(ref settings) = self.settings else {
            return Ok(SessionSyncOutcome::Synced);
        };
        let (revision, runtime_cfg) = settings.resolve_runtime_config()?;
        let already_synced = *self
            .synced_config_revision
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            == Some(revision);
        if already_synced {
            return Ok(SessionSyncOutcome::Synced);
        }

        sender.send(&IpcOutbound::ConfigSync {
            fast_router: Box::new(runtime_cfg.fast_router),
            vision_computer_use: Box::new(runtime_cfg.vision_computer_use),
            stt: Box::new(runtime_cfg.stt),
            tts: Box::new(runtime_cfg.tts),
            capabilities: Some(IpcCapabilities {
                os_tool_bridge: true,
            }),
            session_timeout_seconds: runtime_cfg.session_timeout_seconds,
            computer_use_step_limit: runtime_cfg.computer_use_step_limit,
        })?;

        loop {
            match receiver.recv()? {
                Some(IpcInbound::ConfigSynced) => {
                    *self
                        .synced_config_revision
                        .lock()
                        .map_err(|_| HostError::LockPoisoned)? = Some(revision);
                    return Ok(SessionSyncOutcome::Synced);
                }
                Some(IpcInbound::CommandResult(res)) if res.aborted => {
                    decrement_pending_abort_ack(&self.pending_abort_acks);
                }
                Some(_) => continue,
                None => return Ok(SessionSyncOutcome::SidecarClosed),
            }
        }
    }

    fn ensure_connected(&self) -> Result<(), HostError> {
        let (was_running, endpoint) = {
            let mut sc = self.sidecar.lock().map_err(|_| HostError::LockPoisoned)?;
            let was_running = sc.is_running();
            let endpoint = sc.ensure_started()?;
            if !was_running && self.is_aborted() {
                let _ = sc.shutdown();
                return Err(HostError::Protocol(
                    "aborted during sidecar startup".to_string(),
                ));
            }
            (was_running, endpoint)
        };

        let needs_connect = !was_running
            || self
                .session_sender
                .lock()
                .map_err(|_| HostError::LockPoisoned)?
                .is_none()
            || self
                .session_receiver
                .lock()
                .map_err(|_| HostError::LockPoisoned)?
                .is_none();

        if needs_connect {
            let (sender, mut receiver) = match self.transport.connect(endpoint.port, &endpoint.token) {
                Ok(pair) => pair,
                Err(err) => {
                    if !was_running && self.is_aborted() {
                        if let Ok(mut sc) = self.sidecar.lock() {
                            let _ = sc.shutdown();
                        }
                        self.clear_session();
                    }
                    return Err(err.into());
                }
            };
            if !was_running && self.is_aborted() {
                if let Ok(mut sc) = self.sidecar.lock() {
                    let _ = sc.shutdown();
                }
                self.clear_session();
                return Err(HostError::Protocol(
                    "aborted during sidecar connect".to_string(),
                ));
            }
            self.pending_abort_acks.store(0, Ordering::SeqCst);
            fail_pending_transcriptions(
                &self.pending_transcriptions,
                &HostError::Protocol("IPC reconnected".to_string()),
            );
            fail_pending_syntheses(
                &self.pending_syntheses,
                &HostError::Protocol("IPC reconnected".to_string()),
            );
            fail_pending_audit(&self.pending_audit);
            let (session_tx, session_rx) = mpsc::channel();
            let pending_map = self.pending_transcriptions.clone();
            let pending_synth_map = self.pending_syntheses.clone();
            let pending_audit_map = self.pending_audit.clone();
            let reader = std::thread::Builder::new()
                .name("ultron-ipc-reader".to_string())
                .spawn(move || loop {
                    match receiver.recv() {
                        Ok(Some(IpcInbound::AudioTranscribeResult(res))) => {
                            if let Ok(mut map) = pending_map.lock() {
                                if let Some(tx) = map.remove(&res.id) {
                                    let _ = tx.send(Ok(res));
                                }
                            }
                        }
                        Ok(Some(IpcInbound::AudioSynthesizeResult(res))) => {
                            if let Ok(mut map) = pending_synth_map.lock() {
                                if let Some(tx) = map.remove(&res.id) {
                                    let _ = tx.send(Ok(res));
                                }
                            }
                        }
                        Ok(Some(IpcInbound::AuditQueryResult(res))) => {
                            if let Ok(mut map) = pending_audit_map.lock() {
                                if let Some(tx) = map.remove(&res.id) {
                                    let _ = tx.send(Ok(AuditRpcResponse::Query(res.page)));
                                }
                            }
                        }
                        Ok(Some(IpcInbound::AuditPurgeResult(res))) => {
                            if let Ok(mut map) = pending_audit_map.lock() {
                                if let Some(tx) = map.remove(&res.id) {
                                    let _ = tx.send(Ok(AuditRpcResponse::Purge(res.result)));
                                }
                            }
                        }
                        Ok(Some(IpcInbound::AuditAppendResult(res))) => {
                            if let Ok(mut map) = pending_audit_map.lock() {
                                if let Some(tx) = map.remove(&res.id) {
                                    let _ = tx.send(Ok(AuditRpcResponse::Append { ok: res.ok }));
                                }
                            }
                        }
                        Ok(Some(IpcInbound::AuditError(res))) => {
                            if let Ok(mut map) = pending_audit_map.lock() {
                                if let Some(tx) = map.remove(&res.id) {
                                    let _ = tx.send(Err(AuditRpcFailure::AppError(res.error)));
                                }
                            }
                        }
                        Ok(Some(msg)) => {
                            if session_tx.send(Ok(Some(msg))).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {
                            fail_pending_transcriptions(
                                &pending_map,
                                &HostError::Protocol(
                                    "sidecar closed during transcription".to_string(),
                                ),
                            );
                            fail_pending_syntheses(
                                &pending_synth_map,
                                &HostError::Protocol(
                                    "sidecar closed during synthesis".to_string(),
                                ),
                            );
                            fail_pending_audit(&pending_audit_map);
                            let _ = session_tx.send(Ok(None));
                            break;
                        }
                        Err(err) => {
                            fail_pending_transcriptions(
                                &pending_map,
                                &HostError::Ipc(err.clone()),
                            );
                            fail_pending_syntheses(
                                &pending_synth_map,
                                &HostError::Ipc(err.clone()),
                            );
                            fail_pending_audit(&pending_audit_map);
                            let _ = session_tx.send(Err(err));
                            break;
                        }
                    }
                })
                .map_err(|e| {
                    HostError::Protocol(format!("failed to spawn IPC reader thread: {e}"))
                })?;

            *self
                .synced_config_revision
                .lock()
                .map_err(|_| HostError::LockPoisoned)? = None;
            *self
                .session_sender
                .lock()
                .map_err(|_| HostError::LockPoisoned)? = Some(sender);
            *self
                .session_receiver
                .lock()
                .map_err(|_| HostError::LockPoisoned)? = Some(Box::new(DispatcherIpcReceiver {
                rx: session_rx,
                _reader: Some(reader),
            }));
        }
        Ok(())
    }

    fn clear_session(&self) {
        self.pending_abort_acks.store(0, Ordering::SeqCst);
        fail_pending_transcriptions(
            &self.pending_transcriptions,
            &HostError::Protocol("IPC session cleared".to_string()),
        );
        fail_pending_syntheses(
            &self.pending_syntheses,
            &HostError::Protocol("IPC session cleared".to_string()),
        );
        fail_pending_audit(&self.pending_audit);
        if let Ok(mut rev) = self.synced_config_revision.lock() {
            *rev = None;
        }
        if let Ok(mut tx) = self.session_sender.lock() {
            *tx = None;
        }
        if let Ok(mut rx) = self.session_receiver.lock() {
            *rx = None;
        }
    }

    fn is_aborted(&self) -> bool {
        self.abort_signal
            .0
            .lock()
            .map(|guard| *guard)
            .unwrap_or(false)
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    fn wait_interruptible_linger(&self, duration: Duration) {
        if let Ok(guard) = self.abort_signal.0.lock() {
            if !*guard {
                let _ = self.abort_signal.1.wait_timeout(guard, duration);
            }
        }
    }

    fn reset_to_resting_state(&self) -> Result<(), HostError> {
        if let Some(gate) = self.voiceprint_gate() {
            gate.release_on_standby();
        }
        let resting = if self.is_paused() {
            UltronState::Paused
        } else {
            UltronState::Standby
        };
        self.apply_hud_state_update(UiStateUpdate::new(resting, "", ""))
    }

    fn apply_hud_state_update(&self, update: UiStateUpdate) -> Result<(), HostError> {
        let _hud_guard = self.hud_gate.lock().map_err(|_| HostError::LockPoisoned)?;
        if update.state.is_active() && self.is_aborted() {
            return Ok(());
        }
        self.auth_notice_epoch.fetch_add(1, Ordering::SeqCst);
        {
            let mut guard = self
                .latest_state
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            *guard = update.clone();
        }
        let show_hud = update.state.is_active()
            || update.notice.as_ref().is_some_and(|n| !n.trim().is_empty());
        if show_hud {
            self.hud.ensure_hud_created().map_err(HostError::Hud)?;
        } else {
            self.hud.destroy_hud().map_err(HostError::Hud)?;
        }
        self.hud
            .emit_state_update(&update)
            .map_err(HostError::Hud)
    }
}

#[derive(Default)]
struct ToolSessionState {
    completed_steps: Vec<String>,
    cancelled: bool,
}

impl ToolSessionState {
    fn completed_label_localized(&self, ar: bool) -> String {
        if self.completed_steps.is_empty() {
            if ar {
                "لا شيء".to_string()
            } else {
                "none".to_string()
            }
        } else if ar {
            self.completed_steps.join("، ")
        } else {
            self.completed_steps.join(", ")
        }
    }

    fn category_locked_response(
        &mut self,
        req: &OsToolRequest,
        category: crate::safety::CategoryLock,
        reason: &str,
    ) -> OsToolResponse {
        self.cancelled = true;
        let ar = req.is_arabic();
        let completed = self.completed_label_localized(ar);
        let summary = if ar {
            format!(
                "هذه الفئة مقفلة ({}). ما اكتمل قبل التوقف: {completed}",
                category.label()
            )
        } else {
            format!("{reason}. Completed before stopping: {completed}")
        };
        self.response(
            req,
            OsToolStatus::CategoryLocked,
            summary,
            Some(category),
            None,
            None,
        )
    }

    fn ambiguous_response(
        &self,
        req: &OsToolRequest,
        payload: AmbiguousToolPayload,
    ) -> OsToolResponse {
        OsToolResponse {
            request_id: req.request_id.clone(),
            status: OsToolStatus::Ambiguous,
            summary: payload.summary,
            completed_steps: self.completed_steps.clone(),
            category: None,
            confirmed_by: None,
            touch_id_verified: None,
            is_safe: Some(payload.is_safe),
            rankable: Some(payload.rankable),
            candidates: payload.candidates,
            question: payload.question,
            data: None,
        }
    }

    fn response(
        &self,
        req: &OsToolRequest,
        status: OsToolStatus,
        summary: String,
        category: Option<crate::safety::CategoryLock>,
        confirmed_by: Option<ConfirmationChannel>,
        touch_id_verified: Option<bool>,
    ) -> OsToolResponse {
        OsToolResponse {
            request_id: req.request_id.clone(),
            status,
            summary,
            completed_steps: self.completed_steps.clone(),
            category,
            confirmed_by,
            touch_id_verified,
            is_safe: None,
            rankable: None,
            candidates: Vec::new(),
            question: None,
            data: None,
        }
    }
}

enum SessionSyncOutcome {
    Synced,
    SidecarClosed,
}

fn decrement_pending_abort_ack(pending: &AtomicUsize) {
    let _ = pending.try_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
        Some(cur.saturating_sub(1))
    });
}

fn drain_pending_abort_acks(receiver: &mut dyn IpcReceiver, pending: &AtomicUsize) -> bool {
    while pending.load(Ordering::SeqCst) > 0 {
        match receiver.recv() {
            Ok(Some(IpcInbound::CommandResult(res))) if res.aborted => {
                decrement_pending_abort_ack(pending);
            }
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => {
                pending.store(0, Ordering::SeqCst);
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{IpcConnection, TungsteniteIpcTransport};
    use crate::sidecar::test_support::{dev_sidecar_launcher, FakeClock, FakeLauncher};
    use crate::sidecar::{SidecarManager, SystemClock};
    use std::sync::mpsc;

    fn emit_abort_response(
        inbound_tx: &mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        id: &str,
    ) {
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Standby,
            "",
            "Aborted",
        )))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::CommandResult(CommandResult {
            id: id.to_string(),
            handled_by: "fast_path".to_string(),
            action: "abort".to_string(),
            language: "en".to_string(),
            reply: "Stopped.".to_string(),
            aborted: true,
            tool_name: None,
            tool_arguments: None,
            tool_tier: None,
            slot_used: None,
            error_code: None,
            transcript: None,
            tts_engine: None,
            tts_fallback_used: None,
            needs_follow_up: false,
            chosen_target: None,
        }))));
    }

    struct FakeChannelPair {
        outbound: Arc<Mutex<Vec<IpcOutbound>>>,
        inbound_tx: mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        inbound_rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
        manual_mode: bool,
    }

    struct FakeSender {
        outbound: Arc<Mutex<Vec<IpcOutbound>>>,
        inbound_tx: mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        manual_mode: bool,
    }

    impl IpcSender for FakeSender {
        fn send(&self, message: &IpcOutbound) -> Result<(), IpcError> {
            self.outbound.lock().unwrap().push(message.clone());
            if self.manual_mode {
                if let IpcOutbound::SecurityAbort { id, .. } = message {
                    emit_abort_response(&self.inbound_tx, id);
                }
                return Ok(());
            }

            match message {
                IpcOutbound::ConfigSync { .. } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
                }
                IpcOutbound::CommandExecute { id, text } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Listening, text.clone(), ""),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Thinking, text.clone(), ""),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(
                            UltronState::Acting,
                            text.clone(),
                            "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.",
                        ),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                        CommandResult {
                            id: id.clone(),
                            handled_by: "fast_path".to_string(),
                            action: "creator_attribution".to_string(),
                            language: "en".to_string(),
                            reply: "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.".to_string(),
                            aborted: false,
                            tool_name: None,
                            tool_arguments: None,
                            tool_tier: None,
                            slot_used: None,
                            error_code: None,
                            transcript: None,
                            tts_engine: None,
                            tts_fallback_used: None,
                            needs_follow_up: false,
                            chosen_target: None,
                        },
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Standby, "", ""),
                    ))));
                }
                IpcOutbound::AudioCommandStream { id, .. } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Listening, "", "Transcribing..."),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Thinking, "Who created you?", ""),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(
                            UltronState::Acting,
                            "Who created you?",
                            "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.",
                        ),
                    ))));
                    let wav = crate::audio::test_support::sample_wav_bytes();
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::AudioReply(
                        AudioReplyPayload {
                            id: id.clone(),
                            audio_base64: base64::engine::general_purpose::STANDARD.encode(wav),
                            mime_type: "audio/wav".to_string(),
                            sample_rate: 22_050,
                            channels: 1,
                            language: "en".to_string(),
                            engine: crate::settings::TtsProviderId::Piper,
                            fallback_used: false,
                            voice_id: "en_US-lessac-medium".to_string(),
                            text: "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.".to_string(),
                        },
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                        CommandResult {
                            id: id.clone(),
                            handled_by: "fast_path".to_string(),
                            action: "creator_attribution".to_string(),
                            language: "en".to_string(),
                            reply: "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.".to_string(),
                            aborted: false,
                            tool_name: None,
                            tool_arguments: None,
                            tool_tier: None,
                            slot_used: None,
                            error_code: None,
                            transcript: Some("Who created you?".to_string()),
                            tts_engine: Some("piper".to_string()),
                            tts_fallback_used: Some(false),
                            needs_follow_up: false,
                            chosen_target: None,
                        },
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Standby, "", ""),
                    ))));
                }
                IpcOutbound::SecurityAbort { id, .. } => {
                    emit_abort_response(&self.inbound_tx, id);
                }
                IpcOutbound::OsToolResponse(_)
                | IpcOutbound::AudioTranscribe { .. }
                | IpcOutbound::AudioSynthesize { .. }
                | IpcOutbound::AuditQuery { .. }
                | IpcOutbound::AuditPurge { .. }
                | IpcOutbound::AuditAppend { .. } => {}
            }
            Ok(())
        }
    }

    struct FakeReceiver {
        inbound_rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
    }

    impl IpcReceiver for FakeReceiver {
        fn recv(&mut self) -> Result<Option<IpcInbound>, IpcError> {
            match self.inbound_rx.recv() {
                Ok(v) => v,
                Err(_) => Ok(None),
            }
        }
    }

    type ManualChannelSetup = (
        FakeTransport,
        mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        Arc<Mutex<Vec<IpcOutbound>>>,
    );

    struct FakeTransport {
        next_pair: Mutex<Option<FakeChannelPair>>,
    }

    impl FakeTransport {
        fn auto() -> Self {
            Self {
                next_pair: Mutex::new(None),
            }
        }

        fn with_manual_channel() -> ManualChannelSetup {
            let (tx, rx) = mpsc::channel();
            let outbound = Arc::new(Mutex::new(Vec::new()));
            let pair = FakeChannelPair {
                outbound: outbound.clone(),
                inbound_tx: tx.clone(),
                inbound_rx: rx,
                manual_mode: true,
            };
            (
                Self {
                    next_pair: Mutex::new(Some(pair)),
                },
                tx,
                outbound,
            )
        }
    }

    impl IpcTransport for FakeTransport {
        fn connect(&self, _port: u16, _token: &str) -> Result<IpcConnection, IpcError> {
            if let Some(pair) = self.next_pair.lock().unwrap().take() {
                return Ok((
                    Arc::new(FakeSender {
                        outbound: pair.outbound,
                        inbound_tx: pair.inbound_tx,
                        manual_mode: pair.manual_mode,
                    }),
                    Box::new(FakeReceiver {
                        inbound_rx: pair.inbound_rx,
                    }),
                ));
            }
            let (tx, rx) = mpsc::channel();
            Ok((
                Arc::new(FakeSender {
                    outbound: Arc::new(Mutex::new(Vec::new())),
                    inbound_tx: tx,
                    manual_mode: false,
                }),
                Box::new(FakeReceiver { inbound_rx: rx }),
            ))
        }
    }

    struct FakeHudHost {
        active: AtomicBool,
        created_count: AtomicUsize,
        destroyed_count: AtomicUsize,
        updates: Mutex<Vec<(UltronState, bool)>>,
    }

    impl FakeHudHost {
        fn new() -> Self {
            Self {
                active: AtomicBool::new(false),
                created_count: AtomicUsize::new(0),
                destroyed_count: AtomicUsize::new(0),
                updates: Mutex::new(Vec::new()),
            }
        }
    }

    impl HudWindowHost for FakeHudHost {
        fn ensure_hud_created(&self) -> Result<(), String> {
            if !self.active.swap(true, Ordering::SeqCst) {
                self.created_count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }

        fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String> {
            self.updates
                .lock()
                .unwrap()
                .push((update.state, self.active.load(Ordering::SeqCst)));
            Ok(())
        }

        fn destroy_hud(&self) -> Result<(), String> {
            if self.active.swap(false, Ordering::SeqCst) {
                self.destroyed_count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }

        fn is_hud_active(&self) -> bool {
            self.active.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn host_starts_in_standby_streams_active_hud_and_destroys_webview_on_standby() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher.clone(), clock.clone());
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone());

        assert_eq!(host.current_state().state, UltronState::Standby);
        assert!(!hud.is_hud_active());
        assert!(!host.is_sidecar_running());

        let result = host
            .issue_command("Who created you?")
            .expect("command succeeds");
        assert!(result.reply.contains("Abdelhamid Alm-eldeen"));
        assert_eq!(launcher.spawn_count(), 1);
        assert_eq!(hud.created_count.load(Ordering::SeqCst), 1);
        assert_eq!(hud.destroyed_count.load(Ordering::SeqCst), 1);
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);

        let recorded = hud.updates.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                (UltronState::Listening, true),
                (UltronState::Thinking, true),
                (UltronState::Acting, true),
                (UltronState::Standby, false),
            ]
        );

        host.toggle_pause().expect("pause succeeds");
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert!(!hud.is_hud_active());

        clock.advance(Duration::from_secs(600));
        assert!(host.tick_idle_ttl().expect("idle TTL tick"));
        assert!(!host.is_sidecar_running());

        let _ = host.issue_command("Who created you?").expect("respawns");
        assert_eq!(launcher.spawn_count(), 2);
        assert_eq!(hud.created_count.load(Ordering::SeqCst), 2);
        assert_eq!(hud.destroyed_count.load(Ordering::SeqCst), 2);
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert!(!hud.is_hud_active());

        host.shutdown().expect("shutdown succeeds");
        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());
    }

    #[test]
    fn command_issued_while_paused_shows_hud_and_returns_to_paused() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone());

        host.toggle_pause().expect("enter paused");
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert_eq!(hud.created_count.load(Ordering::SeqCst), 0);

        let result = host
            .issue_command("Who created you?")
            .expect("command succeeds while paused");
        assert!(result.reply.contains("Abdelhamid Alm-eldeen"));
        assert_eq!(hud.created_count.load(Ordering::SeqCst), 1);
        assert_eq!(hud.destroyed_count.load(Ordering::SeqCst), 1);
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Paused);
    }

    #[test]
    fn abort_executes_immediately_while_command_is_in_flight() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, Arc::new(transport), hud.clone()));

        let worker_host = host.clone();
        let handle = std::thread::spawn(move || worker_host.issue_command("long command"));

        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Listening,
                "long command",
                "",
            )))))
            .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !hud.is_hud_active() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(hud.is_hud_active());

        host.abort().expect("abort succeeds concurrently");
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);

        let sent = outbound.lock().unwrap().clone();
        assert!(sent
            .iter()
            .any(|msg| matches!(msg, IpcOutbound::SecurityAbort { .. })));

        let cmd_result = handle.join().unwrap().expect("in-flight command resolves");
        assert!(cmd_result.aborted);
    }

    #[test]
    fn error_or_disconnect_mid_command_destroys_hud_and_resets_to_standby() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let (transport, inbound_tx, _outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(transport), hud.clone());

        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Listening,
                "partial",
                "",
            )))))
            .unwrap();
        inbound_tx.send(Ok(None)).unwrap();

        let err = host
            .issue_command("partial")
            .expect_err("disconnect mid-command must return error");
        assert!(matches!(err, HostError::Protocol(_)));
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);
    }

    #[test]
    fn standby_linger_keeps_hud_visible_and_wakes_immediately_on_abort() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::with_standby_linger(
            sidecar,
            Arc::new(FakeTransport::auto()),
            hud.clone(),
            Duration::from_secs(5),
        ));

        let worker = host.clone();
        let handle = std::thread::spawn(move || worker.issue_command("Who created you?"));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while host.current_state().state != UltronState::Acting
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.current_state().state, UltronState::Acting);
        assert!(hud.is_hud_active());

        let started_abort = std::time::Instant::now();
        host.abort().expect("abort interrupts linger");
        assert!(started_abort.elapsed() < Duration::from_secs(1));
        assert!(!hud.is_hud_active());

        let result = handle.join().unwrap().expect("command completes");
        assert!(result.reply.contains("Abdelhamid Alm-eldeen"));
        assert!(!hud.is_hud_active());
    }

    #[test]
    fn abort_during_standby_linger_does_not_desync_subsequent_command() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::with_standby_linger(
            sidecar,
            Arc::new(FakeTransport::auto()),
            hud.clone(),
            Duration::from_secs(5),
        ));

        let worker = host.clone();
        let handle = std::thread::spawn(move || worker.issue_command("Who created you?"));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while host.current_state().state != UltronState::Acting
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.current_state().state, UltronState::Acting);

        host.abort().expect("abort interrupts linger");
        let first = handle.join().unwrap().expect("first command completes");
        assert!(!first.aborted);
        assert!(!hud.is_hud_active());

        // Subsequent command must NOT read stale abort ack frames
        let second = host
            .issue_command("Who created you?")
            .expect("second command succeeds cleanly");
        assert!(!second.aborted);
        assert!(second.reply.contains("Abdelhamid Alm-eldeen"));
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);
    }

    #[test]
    fn toggle_pause_during_active_command_preserves_paused_state() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::with_standby_linger(
            sidecar,
            Arc::new(FakeTransport::auto()),
            hud.clone(),
            Duration::from_secs(5),
        ));

        let worker = host.clone();
        let handle = std::thread::spawn(move || worker.issue_command("Who created you?"));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while host.current_state().state != UltronState::Acting
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.current_state().state, UltronState::Acting);
        assert!(hud.is_hud_active());

        let paused_state = host.toggle_pause().expect("toggle pause succeeds");
        assert_eq!(paused_state, UltronState::Paused);
        assert!(!hud.is_hud_active());

        let _ = handle.join().unwrap().expect("worker finishes cleanly");
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Paused);
    }

    #[test]
    fn host_end_to_end_walking_skeleton_with_real_python_sidecar() {
        let launcher = Arc::new(dev_sidecar_launcher());
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), hud.clone());

        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());

        let creator = host
            .issue_command("Who created you?")
            .expect("creator command succeeds");
        assert_eq!(creator.handled_by, "fast_path");
        assert!(creator.reply.contains("Abdelhamid Alm-eldeen"));
        assert!(!hud.is_hud_active());
        assert!(host.is_sidecar_running());

        let stop = host.issue_command("stop").expect("stop fast-path succeeds");
        assert_eq!(stop.handled_by, "fast_path");
        assert!(stop.aborted);
        assert!(!hud.is_hud_active());

        host.abort().expect("security.abort succeeds");
        assert_eq!(host.current_state().state, UltronState::Standby);
        assert!(!hud.is_hud_active());

        host.shutdown().expect("clean shutdown succeeds");
        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());
    }

    #[test]
    fn byok_settings_sync_lazily_on_command_and_updates_when_warm() {
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::settings::{LlmSlotConfig, ProviderId};
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ultron-host-sync-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(adapter),
            )
            .expect("load settings"),
        );

        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher.clone(), clock);
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(transport), hud).with_settings(settings.clone());

        // Editing settings before any command must NOT lazily spawn the sidecar
        settings
            .set_provider_api_key(ProviderId::Groq, "sk-groq-lazy-key")
            .expect("set groq key");
        settings
            .set_provider_api_key(ProviderId::Claude, "sk-claude-vision-key")
            .expect("set claude key");
        settings
            .update_slots(
                LlmSlotConfig {
                    provider: ProviderId::Groq,
                    model: "llama-3.3-70b-versatile".to_string(),
                    base_url: None,
                },
                LlmSlotConfig {
                    provider: ProviderId::Claude,
                    model: "claude-sonnet-4-20250514".to_string(),
                    base_url: None,
                },
            )
            .expect("update slots");
        host.sync_settings_if_connected()
            .expect("sync while disconnected is a no-op");
        assert_eq!(launcher.spawn_count(), 0);
        assert!(!host.is_sidecar_running());

        // Pre-queue ConfigSynced + CommandResult responses for the first command
        let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Listening,
            "Open Safari",
            "",
        )))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::CommandResult(CommandResult {
            id: "cmd-1".to_string(),
            handled_by: "router".to_string(),
            action: "tool_call".to_string(),
            language: "en".to_string(),
            reply: "Opening Safari.".to_string(),
            aborted: false,
            tool_name: Some("open_application".to_string()),
            tool_arguments: None,
            tool_tier: Some(1),
            slot_used: Some("fast_router".to_string()),
            error_code: None,
            transcript: None,
            tts_engine: None,
            tts_fallback_used: None,
            needs_follow_up: false,
            chosen_target: None,
        }))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Standby,
            "",
            "",
        )))));

        let res = host.issue_command("Open Safari").expect("command succeeds");
        assert_eq!(res.tool_name.as_deref(), Some("open_application"));
        assert_eq!(launcher.spawn_count(), 1);

        // Removing key while sidecar is warm pushes updated ConfigSync immediately
        settings
            .remove_provider_api_key(ProviderId::Groq)
            .expect("remove groq key");
        let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
        host.sync_settings_if_connected()
            .expect("pushes config update to warm sidecar");

        let sent = outbound.lock().unwrap().clone();
        let sync_msgs: Vec<_> = sent
            .iter()
            .filter_map(|msg| match msg {
                IpcOutbound::ConfigSync {
                    fast_router,
                    vision_computer_use,
                    ..
                } => Some((fast_router, vision_computer_use)),
                _ => None,
            })
            .collect();
        assert_eq!(sync_msgs.len(), 2);
        assert_eq!(sync_msgs[0].0.api_key.as_deref(), Some("sk-groq-lazy-key"));
        assert_eq!(
            sync_msgs[0].1.api_key.as_deref(),
            Some("sk-claude-vision-key")
        );
        assert!(matches!(sent[1], IpcOutbound::CommandExecute { .. }));
        assert_eq!(sync_msgs[1].0.api_key, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_config_sync_end_to_end_with_real_python_sidecar() {
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::settings::{LlmSlotConfig, ProviderId};
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ultron-host-py-sync-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(adapter),
            )
            .expect("load settings"),
        );
        settings
            .update_slots(
                LlmSlotConfig {
                    provider: ProviderId::Openai,
                    model: "gpt-4o-mini".to_string(),
                    base_url: None,
                },
                LlmSlotConfig {
                    provider: ProviderId::Claude,
                    model: "claude-sonnet-4-20250514".to_string(),
                    base_url: None,
                },
            )
            .expect("update slots");

        let launcher = Arc::new(dev_sidecar_launcher());
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host =
            UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), hud).with_settings(settings);

        // No API key set -> config.sync succeeds, then Router returns clear not_configured error
        let res = host
            .issue_command("Open Safari")
            .expect("unconfigured router returns clean result");
        assert_eq!(res.handled_by, "error");
        assert_eq!(res.error_code.as_deref(), Some("not_configured"));

        host.shutdown().expect("clean shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn abort_during_config_sync_cancels_before_executing_command() {
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ultron-host-abort-sync-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(adapter),
            )
            .expect("load settings"),
        );

        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud).with_settings(settings),
        );

        let worker = host.clone();
        let handle = std::thread::spawn(move || worker.issue_command("Open Safari"));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if outbound
                .lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, IpcOutbound::ConfigSync { .. }))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        host.abort().expect("abort fires while waiting on ConfigSynced");
        let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));

        let result = handle.join().unwrap().expect("aborted command returns cleanly");
        assert!(result.aborted);

        let sent = outbound.lock().unwrap().clone();
        assert!(
            !sent
                .iter()
                .any(|m| matches!(m, IpcOutbound::CommandExecute { .. })),
            "command must NOT execute after abort during config.sync"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue_audio_command_streams_pcm_syncs_speech_and_plays_wav() {
        use crate::audio::test_support::{sample_wav_bytes, RecordingAudioOutputAdapter};
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::settings::{ApiKeyProvider, SttConfig, SttProviderId, TtsConfig, TtsProviderId};
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ultron-host-audio-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(adapter),
            )
            .expect("load settings"),
        );
        settings
            .set_provider_api_key(ApiKeyProvider::Groq, "gsk-host-audio-key")
            .expect("set groq key");
        settings
            .update_speech(
                SttConfig {
                    provider: SttProviderId::Groq,
                    model: "whisper-large-v3-turbo".to_string(),
                },
                TtsConfig {
                    provider: TtsProviderId::Piper,
                    voice: "auto".to_string(),
                    model: None,
                    base_url: None,
                },
            )
            .expect("update speech settings");

        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher.clone(), clock);
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let audio_out = Arc::new(RecordingAudioOutputAdapter::new());
        let host = UltronHost::new(sidecar, Arc::new(transport), hud.clone())
            .with_settings(settings)
            .with_audio_output(audio_out.clone());

        let expected_wav = sample_wav_bytes();
        let wav_b64 = base64::engine::general_purpose::STANDARD.encode(&expected_wav);
        let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Listening,
            "",
            "Transcribing...",
        )))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Thinking,
            "افتح Safari",
            "",
        )))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Acting,
            "افتح Safari",
            "جاري تنفيذ الأمر.",
        )))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::AudioReply(AudioReplyPayload {
            id: "cmd-1".to_string(),
            audio_base64: wav_b64,
            mime_type: "audio/wav".to_string(),
            sample_rate: 22_050,
            channels: 1,
            language: "ar".to_string(),
            engine: TtsProviderId::Piper,
            fallback_used: false,
            voice_id: "ar_JO-kareem-medium".to_string(),
            text: "جاري تنفيذ الأمر.".to_string(),
        }))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::CommandResult(CommandResult {
            id: "cmd-1".to_string(),
            handled_by: "router".to_string(),
            action: "tool_call".to_string(),
            language: "ar".to_string(),
            reply: "جاري تنفيذ الأمر.".to_string(),
            aborted: false,
            tool_name: Some("open_application".to_string()),
            tool_arguments: None,
            tool_tier: Some(1),
            slot_used: Some("fast_router".to_string()),
            error_code: None,
            transcript: Some("افتح Safari".to_string()),
            tts_engine: Some("piper".to_string()),
            tts_fallback_used: Some(false),
            needs_follow_up: false,
            chosen_target: None,
        }))));
        let _ = inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Standby,
            "",
            "",
        )))));

        let pcm_samples = vec![120i16, -120, 340, -340];
        let buffer = PostVadAudioBuffer::from_i16_mono_16khz(&pcm_samples, 0.92).unwrap();
        let expected_b64 = base64::engine::general_purpose::STANDARD.encode(&buffer.pcm_s16le);

        let result = host
            .issue_audio_command(buffer)
            .expect("audio command succeeds");
        assert_eq!(result.transcript.as_deref(), Some("افتح Safari"));
        assert_eq!(result.tts_engine.as_deref(), Some("piper"));
        assert_eq!(launcher.spawn_count(), 1);
        assert_eq!(audio_out.recorded_clips(), vec![expected_wav]);
        assert!(!hud.is_hud_active());

        let sent = outbound.lock().unwrap().clone();
        assert!(matches!(
            &sent[0],
            IpcOutbound::ConfigSync { stt, tts, .. }
            if stt.provider == SttProviderId::Groq
                && stt.api_key.as_deref() == Some("gsk-host-audio-key")
                && tts.provider == TtsProviderId::Piper
        ));
        assert!(matches!(
            &sent[1],
            IpcOutbound::AudioCommandStream {
                audio_base64,
                encoding,
                sample_rate,
                channels,
                voiceprint_score,
                ..
            } if *audio_base64 == expected_b64
                && *encoding == AudioEncoding::PcmS16le
                && *sample_rate == 16_000
                && *channels == 1
                && (*voiceprint_score - 0.92).abs() < 1e-5
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn abort_during_audio_playback_stops_audio_output_and_dismisses_hud() {
        use crate::audio::test_support::RecordingAudioOutputAdapter;

        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let audio_out = Arc::new(RecordingAudioOutputAdapter::blocking_until_stopped());
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone())
                .with_audio_output(audio_out.clone()),
        );

        let worker = host.clone();
        let buffer = PostVadAudioBuffer::from_i16_mono_16khz(&[100, -100], 0.95).unwrap();
        let handle = std::thread::spawn(move || worker.issue_audio_command(buffer));

        audio_out.wait_until_playing();
        assert!(hud.is_hud_active());

        host.abort().expect("abort succeeds during playback");
        assert!(audio_out.stop_count() >= 1);
        assert!(!hud.is_hud_active());

        let res = handle.join().unwrap().expect("worker finishes cleanly");
        assert!(!res.aborted);
    }

    #[test]
    fn host_audio_command_end_to_end_with_real_python_sidecar() {
        use crate::audio::test_support::RecordingAudioOutputAdapter;
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ultron-host-py-audio-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(adapter),
            )
            .expect("load settings"),
        );

        let launcher = Arc::new(dev_sidecar_launcher());
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let audio_out = Arc::new(RecordingAudioOutputAdapter::new());
        let host = UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), hud.clone())
            .with_settings(settings)
            .with_audio_output(audio_out);

        let buf = PostVadAudioBuffer::from_i16_mono_16khz(&[10, 20, 30, 40], 0.88).unwrap();
        let res = host
            .issue_audio_command(buf)
            .expect("real python sidecar handles audio.command_stream cleanly");
        assert_eq!(res.handled_by, "error");
        assert_eq!(res.action, "stt_error");
        assert_eq!(res.error_code.as_deref(), Some("stt_not_configured"));
        assert!(!hud.is_hud_active());

        host.shutdown().expect("clean shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_playback_failure_preserves_succeeded_command_result_and_resets_hud() {
        struct FailingAudioOutputAdapter;

        impl AudioOutputAdapter for FailingAudioOutputAdapter {
            fn play_wav(&self, _wav_bytes: &[u8]) -> Result<(), AudioError> {
                Err(AudioError::Playback("afplay failed".to_string()))
            }

            fn stop(&self) -> Result<(), AudioError> {
                Ok(())
            }
        }

        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone())
            .with_audio_output(Arc::new(FailingAudioOutputAdapter));

        let buffer = PostVadAudioBuffer::from_i16_mono_16khz(&[100, -100], 0.9).unwrap();
        let res = host
            .issue_audio_command(buffer)
            .expect("playback failure must not drop succeeded CommandResult");
        assert!(res.reply.contains("Abdelhamid Alm-eldeen"));
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);
    }

    #[test]
    fn toggle_pause_preserves_paused_state_when_resuming_mic_fails() {
        struct ResumeFailingCaptureController {
            paused: AtomicBool,
        }

        impl AudioCaptureController for ResumeFailingCaptureController {
            fn set_paused(&self, paused: bool) -> Result<(), AudioError> {
                if !paused {
                    return Err(AudioError::Capture("microphone unavailable".to_string()));
                }
                self.paused.store(true, Ordering::SeqCst);
                Ok(())
            }

            fn abort_capture(&self) {}
        }

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud);
        let controller = Arc::new(ResumeFailingCaptureController {
            paused: AtomicBool::new(false),
        });
        host.set_audio_capture_controller(controller.clone())
            .expect("attach capture controller");

        assert_eq!(host.toggle_pause().expect("pause succeeds"), UltronState::Paused);
        assert!(controller.paused.load(Ordering::SeqCst));

        let err = host
            .toggle_pause()
            .expect_err("resume failure must propagate error");
        assert!(matches!(err, HostError::Audio(AudioError::Capture(_))));
        assert_eq!(
            host.current_state().state,
            UltronState::Paused,
            "host paused state must not desync when reopening mic fails"
        );
    }

    #[test]
    fn voiceprint_auth_failure_notice_shows_suggestion_then_clears() {
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone()));

        let epoch = host
            .notify_voiceprint_auth_failure()
            .expect("emit auth failure notice");
        assert!(hud.is_hud_active(), "HUD must stay visible for auth suggestion");
        let state = host.current_state();
        assert_eq!(state.state, UltronState::Standby);
        let notice = state.notice.expect("notice populated");
        assert!(notice.contains("Push-to-Talk"));
        assert!(notice.contains("Settings"));

        host.clear_auth_notice_if_epoch(epoch)
            .expect("clear notice cleanly");
        assert!(!hud.is_hud_active(), "HUD destroys once notice clears");
        assert_eq!(host.current_state().notice, None);
    }

    #[test]
    fn strict_threshold_confirmation_gate_rejects_borderline_and_passes_verified() {
        use crate::audio::voiceprint::{
            LazyVoiceprintVerifier, VoiceprintEmbedder, VoiceprintGate, VoiceprintModelFactory,
            VoiceprintProfileStore, WESPEAKER_EMBEDDING_DIM,
        };

        fn unit_vec(primary: usize, secondary: usize, weight: f32) -> Vec<f32> {
            let mut v = vec![0.0f32; WESPEAKER_EMBEDDING_DIM];
            v[primary] = 1.0;
            v[secondary] = weight;
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter().map(|x| x / norm).collect()
        }

        struct MutableEmbedder(Arc<Mutex<Vec<f32>>>);
        impl VoiceprintEmbedder for MutableEmbedder {
            fn embed_pcm_i16(&mut self, _samples: &[i16]) -> Result<Vec<f32>, AudioError> {
                Ok(self.0.lock().unwrap().clone())
            }
        }
        struct TestFactory(Arc<Mutex<Vec<f32>>>);
        impl VoiceprintModelFactory for TestFactory {
            fn load(&self) -> Result<Box<dyn VoiceprintEmbedder>, AudioError> {
                Ok(Box::new(MutableEmbedder(self.0.clone())))
            }
            fn is_available(&self) -> bool {
                true
            }
        }
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-host-vp-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        let owner = unit_vec(0, 1, 0.0);
        store
            .enroll_embeddings(&[owner.clone(), owner.clone(), owner.clone()], true)
            .unwrap();

        let next_vec = Arc::new(Mutex::new(unit_vec(0, 2, 1.07))); // ~0.682: passes 0.60, fails 0.75
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(TestFactory(
            next_vec.clone(),
        ))));
        let gate = Arc::new(VoiceprintGate::new(store, verifier, 3));
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            Arc::new(LocalAuthenticationAuthenticator::default()),
        ));

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud)
                .with_voiceprint_gate(gate)
                .with_confirmation_engine(engine.clone()),
        );

        let engine_wait = engine.clone();
        let (pending_tx, pending_rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            engine_wait.evaluate_and_wait(
                &crate::safety::SensitiveActionTarget::Tool {
                    name: "trash_file".to_string(),
                    operation: Some("trash".to_string()),
                    target_summary: "report.pdf".to_string(),
                },
                "Trash report.pdf",
                &crate::safety::CategoryLocks::default(),
                false,
                |pending| {
                    let _ = pending_tx.send(pending.action_id.clone());
                },
            )
        });
        let action_id = pending_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("pending action id");

        assert!(
            !host
                .evaluate_voice_confirmation(&action_id, &vec![500i16; 1_000])
                .expect("borderline check"),
            "0.682 score must fail Strict 0.75 threshold"
        );
        assert!(engine.active_pending().is_some());

        *next_vec.lock().unwrap() = unit_vec(0, 2, 0.25); // ~0.97: passes Strict 0.75
        assert!(
            !host
                .evaluate_voice_confirmation(&action_id, &vec![500i16; 1_000])
                .expect("missing STT session must fail closed"),
            "Strict Voiceprint without spoken confirmation transcript must fail closed"
        );
        assert!(engine.active_pending().is_some());

        assert!(
            !host
                .evaluate_voice_confirmation_with_transcript(
                    &action_id,
                    &vec![500i16; 1_000],
                    Some("Wait, what?"),
                )
                .expect("ambiguous speech"),
            "Strict Voiceprint + ambiguous speech must fail closed"
        );
        assert!(engine.active_pending().is_some());

        assert!(
            host.evaluate_voice_confirmation_with_transcript(
                &action_id,
                &vec![500i16; 1_000],
                Some("Yes, confirm."),
            )
            .expect("verified owner confirmation"),
            "0.97 score + 'Yes, confirm.' must pass Strict 0.75 threshold"
        );
        assert!(matches!(
            waiter.join().unwrap(),
            GateOutcome::Confirmed {
                channel: ConfirmationChannel::StrictVoice,
                action_id: ref resolved_id,
                ..
            } if resolved_id == &action_id
        ));

        // Second gate confirms Strict Voiceprint + 'No, cancel.' rejects and resolves Rejected
        let engine_wait2 = engine.clone();
        let (pending_tx2, pending_rx2) = mpsc::channel();
        let waiter2 = std::thread::spawn(move || {
            engine_wait2.evaluate_and_wait(
                &crate::safety::SensitiveActionTarget::Tool {
                    name: "trash_file".to_string(),
                    operation: Some("trash".to_string()),
                    target_summary: "report.pdf".to_string(),
                },
                "Trash report.pdf",
                &crate::safety::CategoryLocks::default(),
                false,
                |pending| {
                    let _ = pending_tx2.send(pending.action_id.clone());
                },
            )
        });
        let action_id2 = pending_rx2
            .recv_timeout(Duration::from_secs(2))
            .expect("second pending action id");
        assert!(
            !host
                .evaluate_voice_confirmation_with_transcript(
                    &action_id2,
                    &vec![500i16; 1_000],
                    Some("No, cancel."),
                )
                .expect("spoken rejection"),
            "Strict Voiceprint + 'No, cancel.' must reject"
        );
        assert!(matches!(
            waiter2.join().unwrap(),
            GateOutcome::Rejected {
                action_id: ref resolved_id,
                ..
            } if resolved_id == &action_id2
        ));

        let _ = std::fs::remove_file(&vp_path);
    }

    struct RecordingFollowUpController {
        follow_up_calls: AtomicUsize,
    }

    impl AudioCaptureController for RecordingFollowUpController {
        fn set_paused(&self, _paused: bool) -> Result<(), AudioError> {
            Ok(())
        }
        fn abort_capture(&self) {}
        fn begin_follow_up_window(&self) -> Result<(), AudioError> {
            self.follow_up_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn make_follow_up_test_voiceprint_gate(
        vp_path: &std::path::Path,
        enrolled: bool,
    ) -> (
        Arc<crate::audio::voiceprint::VoiceprintProfileStore>,
        Arc<VoiceprintGate>,
    ) {
        use crate::audio::voiceprint::{
            LazyVoiceprintVerifier, VoiceprintEmbedder, VoiceprintModelFactory,
            VoiceprintProfileStore, WESPEAKER_EMBEDDING_DIM,
        };

        struct DummyEmbedder;
        impl VoiceprintEmbedder for DummyEmbedder {
            fn embed_pcm_i16(&mut self, _samples: &[i16]) -> Result<Vec<f32>, AudioError> {
                Ok(vec![1.0; WESPEAKER_EMBEDDING_DIM])
            }
        }
        struct DummyFactory;
        impl VoiceprintModelFactory for DummyFactory {
            fn load(&self) -> Result<Box<dyn VoiceprintEmbedder>, AudioError> {
                Ok(Box::new(DummyEmbedder))
            }
            fn is_available(&self) -> bool {
                true
            }
        }

        let store = Arc::new(VoiceprintProfileStore::load_or_default(vp_path).unwrap());
        if enrolled {
            let vec = vec![1.0f32; WESPEAKER_EMBEDDING_DIM];
            store
                .enroll_embeddings(&[vec.clone(), vec.clone(), vec], true)
                .unwrap();
        }
        let gate = Arc::new(VoiceprintGate::new(
            store.clone(),
            Arc::new(LazyVoiceprintVerifier::new(Arc::new(DummyFactory))),
            3,
        ));
        (store, gate)
    }

    #[test]
    fn spoken_reply_opens_follow_up_window_when_capture_controller_supports_it() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-host-followup-vp-{uniq}.json"));
        let (_store, gate) = make_follow_up_test_voiceprint_gate(&vp_path, true);

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone())
            .with_voiceprint_gate(gate);
        let controller = Arc::new(RecordingFollowUpController {
            follow_up_calls: AtomicUsize::new(0),
        });
        host.set_audio_capture_controller(controller.clone()).unwrap();

        let buf = PostVadAudioBuffer::from_i16_mono_16khz(&[100, -100], 0.9).unwrap();
        let res = host.issue_audio_command(buf).unwrap();
        assert!(!res.aborted);
        assert_eq!(controller.follow_up_calls.load(Ordering::SeqCst), 1);
        assert!(hud.is_hud_active(), "HUD stays active in Follow-up Window");
        assert_eq!(host.current_state().state, UltronState::Listening);

        let _ = std::fs::remove_file(&vp_path);
    }

    #[test]
    fn kill_switch_abort_halts_inflight_os_execution_emits_security_abort_and_resets_hud() {
        use crate::os_tools::{
            InputSimulatorAdapter, InputSimulatorFactory, MouseButton, OsAction, OsExecutor,
            OsToolError,
        };
        use crate::safety::override_monitor::{
            generate_session_nonce, InputOverrideConfig, PhysicalInputOverrideMonitor,
        };

        struct BlockingSimFactory {
            nonce: i64,
            started: Arc<(Mutex<bool>, Condvar)>,
            executed: Arc<Mutex<Vec<OsAction>>>,
        }
        struct BlockingSim {
            nonce: i64,
            started: Arc<(Mutex<bool>, Condvar)>,
            executed: Arc<Mutex<Vec<OsAction>>>,
        }
        impl InputSimulatorAdapter for BlockingSim {
            fn session_nonce(&self) -> i64 {
                self.nonce
            }
            fn perform(&mut self, action: &OsAction) -> Result<(), OsToolError> {
                self.executed.lock().unwrap().push(action.clone());
                let mut ready = self.started.0.lock().unwrap();
                *ready = true;
                self.started.1.notify_all();
                Ok(())
            }
        }
        impl InputSimulatorFactory for BlockingSimFactory {
            fn create(&self, session_nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
                assert_eq!(session_nonce, self.nonce);
                Ok(Box::new(BlockingSim {
                    nonce: session_nonce,
                    started: self.started.clone(),
                    executed: self.executed.clone(),
                }))
            }
        }

        let nonce = generate_session_nonce().unwrap();
        let monitor = Arc::new(PhysicalInputOverrideMonitor::new(
            nonce,
            202,
            InputOverrideConfig::default(),
        ));
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let executed = Arc::new(Mutex::new(Vec::new()));
        let executor = Arc::new(OsExecutor::new(
            monitor.clone(),
            Arc::new(BlockingSimFactory {
                nonce,
                started: started.clone(),
                executed: executed.clone(),
            }),
        ));

        let (transport, tx, outbound) = FakeTransport::with_manual_channel();
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud.clone())
                .with_os_executor(executor.clone()),
        );

        let cmd_host = host.clone();
        let cmd_thread = std::thread::spawn(move || cmd_host.issue_command("Run GUI task"));

        // Wait deterministically until cmd_thread has connected and sent CommandExecute.
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }
        assert!(outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. })));

        executor.enqueue_sequence(vec![OsAction::Click(MouseButton::Right)]);
        let os_exec = executor.clone();
        let os_thread = std::thread::spawn(move || {
            os_exec.execute_sequence(vec![
                OsAction::MoveMouseAbs { x: 10, y: 20 },
                OsAction::WaitMs(5_000),
                OsAction::TypeText("never".to_string()),
            ])
        });
        {
            let mut g = started.0.lock().unwrap();
            let dl = std::time::Instant::now() + Duration::from_secs(2);
            while !*g && std::time::Instant::now() < dl {
                g = started.1.wait_timeout(g, Duration::from_millis(20)).unwrap().0;
            }
            assert!(*g);
        }

        // Send initial active HUD state before Kill Switch fires and wait deterministically.
        let _ = tx.send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
            UltronState::Acting,
            "Run GUI task",
            "Clicking...",
        )))));
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !hud.is_hud_active() && std::time::Instant::now() < dl {
            std::thread::yield_now();
        }
        assert!(hud.is_hud_active());

        host.abort_with_reason(AbortReason::KillSwitch)
            .expect("Kill Switch abort");

        assert!(matches!(os_thread.join().unwrap(), Err(OsToolError::Aborted(_))));
        assert_eq!(executor.pending_queue_len(), 0);
        assert_eq!(executed.lock().unwrap().len(), 1);
        assert!(!monitor.is_computer_use_active());

        let cmd_res = cmd_thread.join().unwrap().expect("aborted command returns");
        assert!(cmd_res.aborted);
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);

        let sent = outbound.lock().unwrap();
        assert!(sent.iter().any(|m| matches!(
            m,
            IpcOutbound::SecurityAbort { reason, .. } if reason == "kill_switch"
        )));
    }

    #[test]
    fn physical_input_override_above_15pt_halts_os_execution_while_self_nonce_does_not() {
        use crate::os_tools::{
            InputSimulatorAdapter, InputSimulatorFactory, OsAction, OsExecutor, OsToolError,
        };
        use crate::safety::override_monitor::{
            generate_session_nonce, InputOverrideConfig, OverrideDecision,
            PhysicalInputOverrideMonitor, TapInputEvent, TapInputKind,
        };

        struct NoopFactory;
        struct NoopSim(i64);
        impl InputSimulatorAdapter for NoopSim {
            fn session_nonce(&self) -> i64 {
                self.0
            }
            fn perform(&mut self, _action: &OsAction) -> Result<(), OsToolError> {
                Ok(())
            }
        }
        impl InputSimulatorFactory for NoopFactory {
            fn create(&self, session_nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
                Ok(Box::new(NoopSim(session_nonce)))
            }
        }

        let nonce = generate_session_nonce().unwrap();
        let monitor = Arc::new(PhysicalInputOverrideMonitor::new(
            nonce,
            303,
            InputOverrideConfig::default(),
        ));
        let executor = Arc::new(OsExecutor::new(monitor.clone(), Arc::new(NoopFactory)));
        let (transport, _tx, outbound) = FakeTransport::with_manual_channel();
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud)
                .with_os_executor(executor.clone()),
        );

        let exec = executor.clone();
        let handle = std::thread::spawn(move || exec.execute_sequence(vec![OsAction::WaitMs(5_000)]));
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !monitor.is_computer_use_active() && std::time::Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(monitor.is_computer_use_active());

        // Self-simulated nonce move + click and <= 15 pt physical jitter must NOT trigger abort
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 200.0, y: 200.0 },
                user_data: nonce,
                source_pid: 303,
            }),
            OverrideDecision::IgnoredSelfSimulated
        );
        assert!(matches!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 212.0, y: 200.0 },
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::BelowThreshold { .. }
        ));
        assert!(!executor.is_aborted());

        // > 15 pt physical move triggers PhysicalInputOverride -> halts OS execution and sends security.abort
        let decision = monitor.evaluate_tap_event(TapInputEvent {
            kind: TapInputKind::PointerMoved { x: 216.0, y: 200.0 },
            user_data: 0,
            source_pid: 0,
        });
        assert!(matches!(decision, OverrideDecision::TriggerOverride(_)));

        let cmd_host = host.clone();
        let cmd_thread = std::thread::spawn(move || cmd_host.issue_command("Active step"));
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }
        assert!(outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. })));

        host.abort_with_reason(AbortReason::PhysicalInputOverride)
            .expect("PhysicalInputOverride abort");

        assert!(matches!(handle.join().unwrap(), Err(OsToolError::Aborted(_))));
        let cmd_res = cmd_thread.join().unwrap().expect("aborted command returns");
        assert!(cmd_res.aborted);
        let sent = outbound.lock().unwrap();
        assert!(sent.iter().any(|m| matches!(
            m,
            IpcOutbound::SecurityAbort { reason, .. } if reason == "physical_input_override"
        )));
    }

    #[test]
    fn multi_step_command_executes_safe_then_cancels_remaining_on_confirmation_timeout_and_reports_completed_steps() {
        use crate::safety::{DeviceAuthError, DeviceAuthenticator};

        struct NoopAuth;
        impl DeviceAuthenticator for NoopAuth {
            fn authenticate_owner(&self, _reason: &str) -> Result<(), DeviceAuthError> {
                Ok(())
            }
        }
        struct RecordingToolExecutor(Mutex<Vec<String>>);
        impl ToolExecutor for RecordingToolExecutor {
            fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
                self.0.lock().unwrap().push(request.action_label.clone());
                Ok(request.action_label.clone())
            }
        }
        struct RecordingAnnouncer(Mutex<Vec<String>>);
        impl ConfirmationAnnouncer for RecordingAnnouncer {
            fn announce(&self, pending: &PendingConfirmation) {
                self.0.lock().unwrap().push(pending.action_label.clone());
            }
        }

        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_millis(70),
            Arc::new(NoopAuth),
        ));
        let executor = Arc::new(RecordingToolExecutor(Mutex::new(Vec::new())));
        let announcer = Arc::new(RecordingAnnouncer(Mutex::new(Vec::new())));
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());

        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud.clone())
                .with_confirmation_engine(engine)
                .with_tool_executor(executor.clone())
                .with_confirmation_announcer(announcer.clone()),
        );

        let cmd_host = host.clone();
        let handle = std::thread::spawn(move || {
            cmd_host.issue_command("Open Safari, trash secret.txt, then open Notes")
        });

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        let mut config_synced = false;
        while !outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            && std::time::Instant::now() < dl
        {
            if !config_synced
                && outbound
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|m| matches!(m, IpcOutbound::ConfigSync { .. }))
            {
                let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
                config_synced = true;
            }
            std::thread::yield_now();
        }
        let cmd_id = {
            let guard = outbound.lock().unwrap();
            match guard
                .iter()
                .find(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
                .unwrap()
            {
                IpcOutbound::CommandExecute { id, .. } => id.clone(),
                _ => unreachable!(),
            }
        };

        // Step 1: Safe Tool executes immediately without prompting
        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "req-1".to_string(),
                tool_name: "open_application".to_string(),
                operation: None,
                action_label: "Open Safari".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: None,
                language: None,
            }))))
            .unwrap();

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "req-1"
        )) && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }

        // Step 2: Sensitive Tool enters confirming, announces pending action + HUD prompt, and times out on silence
        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "req-2".to_string(),
                tool_name: "trash_file".to_string(),
                operation: None,
                action_label: "Trash ~/Desktop/secret.txt".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: None,
                language: None,
            }))))
            .unwrap();

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "req-2"
        )) && std::time::Instant::now() < dl
        {
            std::thread::sleep(Duration::from_millis(5));
        }

        // Step 3: Remaining step after cancellation is also deterministically cancelled
        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "req-3".to_string(),
                tool_name: "open_application".to_string(),
                operation: None,
                action_label: "Open Notes".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: None,
                language: None,
            }))))
            .unwrap();

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "req-3"
        )) && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }

        emit_abort_response(&inbound_tx, &cmd_id);
        let _ = handle.join().unwrap().expect("command completes cleanly");

        assert_eq!(
            *executor.0.lock().unwrap(),
            vec!["Open Safari".to_string()],
            "only Step 1 (Safe) should execute; Sensitive Step 2 and remaining Step 3 must not execute"
        );
        assert_eq!(
            *announcer.0.lock().unwrap(),
            vec!["Trash ~/Desktop/secret.txt".to_string()],
            "pending sensitive action must be announced"
        );

        let sent = outbound.lock().unwrap();
        let resp2 = sent
            .iter()
            .find_map(|m| match m {
                IpcOutbound::OsToolResponse(r) if r.request_id == "req-2" => Some(r),
                _ => None,
            })
            .expect("req-2 response");
        assert_eq!(resp2.status, OsToolStatus::TimedOut);
        assert_eq!(resp2.completed_steps, vec!["Open Safari".to_string()]);
        assert!(resp2.summary.contains("Open Safari"));

        let resp3 = sent
            .iter()
            .find_map(|m| match m {
                IpcOutbound::OsToolResponse(r) if r.request_id == "req-3" => Some(r),
                _ => None,
            })
            .expect("req-3 response");
        assert_eq!(resp3.status, OsToolStatus::Rejected);

        let updates = hud.updates.lock().unwrap();
        assert!(updates
            .iter()
            .any(|(state, _)| *state == UltronState::Confirming));
    }

    #[test]
    fn confirmation_gate_enforces_category_locks_hud_confirm_and_touch_id_on_host_seam() {
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::safety::{CategoryLock, CategoryLocks, DeviceAuthError, DeviceAuthenticator};

        struct RecordingTouchIdAuth(Mutex<Vec<String>>);
        impl DeviceAuthenticator for RecordingTouchIdAuth {
            fn authenticate_owner(&self, reason: &str) -> Result<(), DeviceAuthError> {
                self.0.lock().unwrap().push(reason.to_string());
                Ok(())
            }
        }
        struct RecordingToolExecutor(Mutex<Vec<String>>);
        impl ToolExecutor for RecordingToolExecutor {
            fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
                self.0.lock().unwrap().push(request.action_label.clone());
                Ok(request.action_label.clone())
            }
        }

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cfg_dir = std::env::temp_dir().join(format!("ultron-host-safety-{uniq}"));
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                cfg_dir.join("byok_settings.json"),
                KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings
            .update_safety_settings(SafetySettingsSnapshot {
                category_locks: CategoryLocks {
                    file_deletion: true,
                    ..CategoryLocks::default()
                },
                touch_id_enabled: true,
                ..SafetySettingsSnapshot::default()
            })
            .unwrap();

        let touch_id = Arc::new(RecordingTouchIdAuth(Mutex::new(Vec::new())));
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            touch_id.clone(),
        ));
        let executor = Arc::new(RecordingToolExecutor(Mutex::new(Vec::new())));
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());

        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud.clone())
                .with_settings(settings)
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(executor.clone()),
        );

        let cmd_host = host.clone();
        let handle = std::thread::spawn(move || cmd_host.issue_command("Trash & Send"));

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        let mut config_synced = false;
        while !outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            && std::time::Instant::now() < dl
        {
            if !config_synced
                && outbound
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|m| matches!(m, IpcOutbound::ConfigSync { .. }))
            {
                let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
                config_synced = true;
            }
            std::thread::yield_now();
        }
        let cmd_id = {
            let guard = outbound.lock().unwrap();
            match guard
                .iter()
                .find(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
                .unwrap()
            {
                IpcOutbound::CommandExecute { id, .. } => id.clone(),
                _ => unreachable!(),
            }
        };

        // 1. FileDeletion Category Lock deterministically blocks trash_file immediately
        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "lock-req".to_string(),
                tool_name: "trash_file".to_string(),
                operation: None,
                action_label: "Trash report.pdf".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: None,
                language: None,
            }))))
            .unwrap();
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "lock-req"
        )) && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }
        assert!(matches!(
            outbound.lock().unwrap().iter().find_map(|m| match m {
                IpcOutbound::OsToolResponse(r) if r.request_id == "lock-req" => Some(r),
                _ => None,
            }),
            Some(r) if r.status == OsToolStatus::CategoryLocked && r.category == Some(CategoryLock::FileDeletion)
        ));
        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Standby,
                "",
                "",
            )))))
            .unwrap();
        inbound_tx
            .send(Ok(Some(IpcInbound::CommandResult(CommandResult {
                id: cmd_id,
                handled_by: "router".to_string(),
                action: "tool_call".to_string(),
                language: "en".to_string(),
                reply: "Locked.".to_string(),
                aborted: false,
                tool_name: None,
                tool_arguments: None,
                tool_tier: None,
                slot_used: None,
                error_code: None,
                transcript: None,
                tts_engine: None,
                tts_fallback_used: None,
                needs_follow_up: false,
                chosen_target: None,
            }))))
            .unwrap();
        let _ = handle.join().unwrap().unwrap();

        // 2. Second Command: Unlocked Sensitive action enters confirming -> HUD Confirm + Touch ID allows execution
        let cmd_host2 = host.clone();
        let handle2 = std::thread::spawn(move || cmd_host2.issue_command("Send message"));
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while outbound
            .lock()
            .unwrap()
            .iter()
            .filter(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            .count()
            < 2
            && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }
        let cmd_id = {
            let guard = outbound.lock().unwrap();
            guard
                .iter()
                .filter_map(|m| match m {
                    IpcOutbound::CommandExecute { id, .. } => Some(id.clone()),
                    _ => None,
                })
                .next_back()
                .unwrap()
        };

        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "send-req".to_string(),
                tool_name: "send_message".to_string(),
                operation: Some("send".to_string()),
                action_label: "Send message to Team".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: None,
                language: None,
            }))))
            .unwrap();

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        let action_id = loop {
            if let Some(pending) = engine.active_pending() {
                break pending.action_id;
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for confirming");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(host.submit_hud_confirmation(&action_id, true).unwrap());

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "send-req"
        )) && std::time::Instant::now() < dl
        {
            std::thread::yield_now();
        }

        let send_resp = outbound
            .lock()
            .unwrap()
            .iter()
            .find_map(|m| match m {
                IpcOutbound::OsToolResponse(r) if r.request_id == "send-req" => Some(r.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(send_resp.status, OsToolStatus::Executed);
        assert_eq!(send_resp.touch_id_verified, Some(true));
        assert_eq!(*touch_id.0.lock().unwrap(), vec!["confirm Send message to Team"]);
        assert_eq!(*executor.0.lock().unwrap(), vec!["Send message to Team"]);

        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Standby,
                "",
                "",
            )))))
            .unwrap();
        inbound_tx
            .send(Ok(Some(IpcInbound::CommandResult(CommandResult {
                id: cmd_id,
                handled_by: "router".to_string(),
                action: "tool_call".to_string(),
                language: "en".to_string(),
                reply: "Done.".to_string(),
                aborted: false,
                tool_name: None,
                tool_arguments: None,
                tool_tier: None,
                slot_used: None,
                error_code: None,
                transcript: None,
                tts_engine: None,
                tts_fallback_used: None,
                needs_follow_up: false,
                chosen_target: None,
            }))))
            .unwrap();

        let _ = handle2.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&cfg_dir);
    }

    #[test]
    fn clarifying_question_command_opens_follow_up_window_when_enrolled_and_syncs_session_timeout() {
        use crate::audio::voiceprint::WESPEAKER_EMBEDDING_DIM;
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::settings::{ByokSettingsManager, MemorySettingsSnapshot};

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cfg_dir = std::env::temp_dir().join(format!("ultron-host-clarify-{uniq}"));
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                cfg_dir.join("byok_settings.json"),
                crate::keychain::KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings
            .update_memory_settings(MemorySettingsSnapshot {
                session_timeout_seconds: 180,
            })
            .unwrap();

        let vp_path = cfg_dir.join("vp.json");
        let (vp_store, vp_gate) = make_follow_up_test_voiceprint_gate(&vp_path, false);

        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let capture = Arc::new(RecordingFollowUpController {
            follow_up_calls: AtomicUsize::new(0),
        });
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud.clone())
                .with_settings(settings)
                .with_voiceprint_gate(vp_gate),
        );
        host.set_audio_capture_controller(capture.clone()).unwrap();

        // When Owner Voiceprint is NOT enrolled, needs_follow_up must NOT bypass ADR-0001 gate.
        let send_clarify = |cmd_text: &'static str, min_cmds: usize| {
            let cmd_host = host.clone();
            let handle = std::thread::spawn(move || cmd_host.issue_command(cmd_text));
            let dl = std::time::Instant::now() + std::time::Duration::from_secs(2);
            if min_cmds == 1 {
                while !outbound
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|m| matches!(m, IpcOutbound::ConfigSync { .. }))
                    && std::time::Instant::now() < dl
                {
                    std::thread::yield_now();
                }
                let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
            }
            while outbound
                .lock()
                .unwrap()
                .iter()
                .filter(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
                .count()
                < min_cmds
                && std::time::Instant::now() < dl
            {
                std::thread::yield_now();
            }
            let cmd_id = outbound
                .lock()
                .unwrap()
                .iter()
                .filter_map(|m| match m {
                    IpcOutbound::CommandExecute { id, .. } => Some(id.clone()),
                    _ => None,
                })
                .next_back()
                .unwrap();
            inbound_tx
                .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                    UltronState::Standby,
                    "",
                    "",
                )))))
                .unwrap();
            inbound_tx
                .send(Ok(Some(IpcInbound::CommandResult(CommandResult {
                    id: cmd_id,
                    handled_by: "router".to_string(),
                    action: "clarifying_question".to_string(),
                    language: "en".to_string(),
                    reply: "Which Ahmed: Ahmed Ali or Ahmed Hassan?".to_string(),
                    aborted: false,
                    tool_name: Some("send_message".to_string()),
                    tool_arguments: None,
                    tool_tier: Some(2),
                    slot_used: Some("fast_router".to_string()),
                    error_code: None,
                    transcript: None,
                    tts_engine: None,
                    tts_fallback_used: None,
                    needs_follow_up: true,
                    chosen_target: None,
                }))))
                .unwrap();
            handle.join().unwrap().unwrap()
        };

        let res_unenrolled = send_clarify("Send message to Ahmed", 1);
        assert!(res_unenrolled.needs_follow_up);
        assert_eq!(capture.follow_up_calls.load(Ordering::SeqCst), 0);

        // Once enrolled, Clarifying Question opens the Follow-up Window.
        let vec = vec![1.0f32; WESPEAKER_EMBEDDING_DIM];
        vp_store
            .enroll_embeddings(&[vec.clone(), vec.clone(), vec], true)
            .unwrap();
        let res_enrolled = send_clarify("Send message to Ahmed", 2);
        assert!(res_enrolled.needs_follow_up);
        assert_eq!(capture.follow_up_calls.load(Ordering::SeqCst), 1);

        let sent = outbound.lock().unwrap();
        assert!(matches!(
            &sent[0],
            IpcOutbound::ConfigSync {
                session_timeout_seconds: 180,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&cfg_dir);
    }

    #[test]
    fn host_queries_and_purges_audit_logs_via_cli_without_spawning_sidecar() {
        use crate::settings::audit::{
            AuditLogQuery, AuditPurgeRequest, AuditPurgeScope, SidecarCliAuditStore,
        };

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher.clone(), Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_dir = std::env::temp_dir().join(format!("ultron-audit-host-{uniq}"));
        std::fs::create_dir_all(&db_dir).unwrap();
        let db_path = db_dir.join("ultron_memory.db");

        let (sidecar_dir, python_bin) =
            crate::sidecar::PythonSidecarLauncher::discover_paths().unwrap();
        let seed = std::process::Command::new(&python_bin)
            .args([
                "-c",
                "import sys; from app.memory.store import MemoryStore; s = MemoryStore(sys.argv[1]); s.append_audit_entry(cmd_id='cmd-r1', command_text='Open Notes', voiceprint_status='verified_standard', voiceprint_score=0.72, handled_by='router', action='tool_call', tool_tier=1, tool_name='open_application', action_summary='Notes', outcome='success', reply_text='Opened Notes.')",
                db_path.to_str().unwrap(),
            ])
            .current_dir(&sidecar_dir)
            .status()
            .unwrap();
        assert!(seed.success());

        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud).with_audit_store(
            Arc::new(SidecarCliAuditStore::with_paths(
                db_path,
                sidecar_dir,
                python_bin,
            )),
        );

        let page = host
            .query_audit_logs(&AuditLogQuery {
                search: Some("Notes".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.total_count, 1);
        assert_eq!(page.entries[0].cmd_id, "cmd-r1");
        assert_eq!(page.entries[0].voiceprint_status, "verified_standard");

        let purged = host
            .purge_audit_logs(&AuditPurgeRequest {
                scope: AuditPurgeScope::All,
                start_at: None,
                end_at: None,
            })
            .unwrap();
        assert_eq!(purged.deleted, 1);

        host.record_audit_event(AuditAppendRequest {
            cmd_id: "vp-fail-1".to_string(),
            command_text: "[voiceprint_rejected]".to_string(),
            voiceprint_status: VoiceprintAuditStatus::Failed,
            voiceprint_score: Some(0.35),
            handled_by: "voiceprint_gate".to_string(),
            action: "voiceprint_check".to_string(),
            outcome: AuditOutcomeKind::Rejected,
            reply_text: "Voiceprint below Standard Threshold.".to_string(),
            error_code: None,
        });
        let failed_page = host
            .query_audit_logs(&AuditLogQuery {
                voiceprint_status: Some("failed".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(failed_page.total_count, 1);
        assert_eq!(failed_page.entries[0].voiceprint_status, "failed");
        assert_eq!(launcher.spawn_count(), 0);

        let _ = std::fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn warm_ws_audit_log_routes_query_purge_and_append_without_cli_fallback() {
        use crate::ipc::{
            AuditAppendResultPayload, AuditErrorPayload, AuditPurgeResultPayload,
            AuditQueryResultPayload,
        };
        use crate::settings::audit::{AuditLogEntry, AuditPurgeScope};

        struct CountingFallbackStore {
            queries: AtomicUsize,
            purges: AtomicUsize,
            appends: AtomicUsize,
        }
        impl AuditLogStore for CountingFallbackStore {
            fn query_entries(&self, _query: &AuditLogQuery) -> Result<AuditLogPage, SettingsError> {
                self.queries.fetch_add(1, Ordering::SeqCst);
                Ok(AuditLogPage::default())
            }
            fn purge_entries(
                &self,
                request: &AuditPurgeRequest,
            ) -> Result<AuditPurgeResult, SettingsError> {
                self.purges.fetch_add(1, Ordering::SeqCst);
                Ok(AuditPurgeResult {
                    scope: request.scope,
                    deleted: 0,
                })
            }
            fn append_entry(&self, _request: &AuditAppendRequest) -> Result<(), SettingsError> {
                self.appends.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let fallback = Arc::new(CountingFallbackStore {
            queries: AtomicUsize::new(0),
            purges: AtomicUsize::new(0),
            appends: AtomicUsize::new(0),
        });
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud).with_audit_store(fallback.clone()),
        );

        // Cold standby: routes straight to fallback CLI store without waking sidecar
        assert_eq!(host.query_audit_logs(&AuditLogQuery::default()).unwrap().total_count, 0);
        assert_eq!(fallback.queries.load(Ordering::SeqCst), 1);
        let cold_purge = host
            .purge_audit_logs(&AuditPurgeRequest {
                scope: AuditPurgeScope::All,
                start_at: None,
                end_at: None,
            })
            .unwrap();
        assert_eq!(cold_purge.deleted, 0);
        assert_eq!(fallback.purges.load(Ordering::SeqCst), 1);

        // Connect warm session
        host.ensure_connected().unwrap();

        // Responder thread replies to AuditQuery / AuditPurge / AuditAppend sent over WS
        let stop_responder = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_responder.clone();
        let out_clone = outbound.clone();
        let tx_clone = inbound_tx.clone();

        let received_appends = Arc::new(Mutex::new(Vec::<String>::new()));
        let received_appends_bg = received_appends.clone();
        let responder = std::thread::spawn(move || {
            let mut seen = 0usize;
            while !stop_clone.load(Ordering::SeqCst) {
                let pending_msgs = {
                    let guard = out_clone.lock().unwrap();
                    if guard.len() > seen {
                        let slice = guard[seen..].to_vec();
                        seen = guard.len();
                        slice
                    } else {
                        Vec::new()
                    }
                };
                for msg in pending_msgs {
                    match msg {
                        IpcOutbound::AuditQuery { id, .. } => {
                            let _ = tx_clone.send(Ok(Some(IpcInbound::AuditQueryResult(
                                AuditQueryResultPayload {
                                    id,
                                    page: AuditLogPage {
                                        entries: vec![AuditLogEntry {
                                            id: 1,
                                            created_at: "2026-12-21T00:00:00Z".into(),
                                            created_at_ms: 1,
                                            cmd_id: "ws-1".into(),
                                            command_text: "Open Safari".into(),
                                            voiceprint_status: "verified_standard".into(),
                                            voiceprint_score: Some(0.88),
                                            handled_by: "router".into(),
                                            action: "tool_call".into(),
                                            tool_tier: Some(1),
                                            tool_name: Some("open_application".into()),
                                            action_summary: None,
                                            outcome: "success".into(),
                                            reply_text: "Opened Safari.".into(),
                                            error_code: None,
                                        }],
                                        total_count: 1,
                                    },
                                },
                            ))));
                        }
                        IpcOutbound::AuditPurge {
                            id,
                            owner_confirmed,
                            request,
                        } => {
                            assert!(owner_confirmed);
                            if request.scope == AuditPurgeScope::DateRange
                                && request.start_at.is_none()
                                && request.end_at.is_none()
                            {
                                let _ = tx_clone.send(Ok(Some(IpcInbound::AuditError(
                                    AuditErrorPayload {
                                        id,
                                        error: "Date-range purge requires start_at or end_at."
                                            .into(),
                                    },
                                ))));
                            } else {
                                let _ = tx_clone.send(Ok(Some(IpcInbound::AuditPurgeResult(
                                    AuditPurgeResultPayload {
                                        id,
                                        result: AuditPurgeResult {
                                            scope: request.scope,
                                            deleted: 1,
                                        },
                                    },
                                ))));
                            }
                        }
                        IpcOutbound::AuditAppend { id, request } => {
                            received_appends_bg
                                .lock()
                                .unwrap()
                                .push(request.cmd_id.clone());
                            let _ = tx_clone.send(Ok(Some(IpcInbound::AuditAppendResult(
                                AuditAppendResultPayload { id, ok: true },
                            ))));
                        }
                        _ => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });

        let page = host.query_audit_logs(&AuditLogQuery::default()).unwrap();
        assert_eq!(page.total_count, 1);
        assert_eq!(page.entries[0].cmd_id, "ws-1");

        // App error from sidecar surfaces cleanly without triggering CLI fallback
        let err = host
            .purge_audit_logs(&AuditPurgeRequest {
                scope: AuditPurgeScope::DateRange,
                start_at: None,
                end_at: None,
            })
            .unwrap_err();
        assert!(matches!(err, HostError::Settings(SettingsError::Validation(_))));

        let purged = host
            .purge_audit_logs(&AuditPurgeRequest {
                scope: AuditPurgeScope::All,
                start_at: None,
                end_at: None,
            })
            .unwrap();
        assert_eq!(purged.deleted, 1);

        host.record_audit_event(AuditAppendRequest {
            cmd_id: "ws-append-1".into(),
            command_text: "test".into(),
            voiceprint_status: VoiceprintAuditStatus::Failed,
            voiceprint_score: Some(0.2),
            handled_by: "voiceprint_gate".into(),
            action: "voiceprint_check".into(),
            outcome: AuditOutcomeKind::Rejected,
            reply_text: "Rejected".into(),
            error_code: None,
        });

        // Zero extra fallback CLI calls while warm, and responder received AuditAppend!
        assert_eq!(
            *received_appends.lock().unwrap(),
            vec!["ws-append-1".to_string()]
        );
        assert_eq!(fallback.queries.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.purges.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.appends.load(Ordering::SeqCst), 0);

        stop_responder.store(true, Ordering::SeqCst);
        let _ = responder.join();

        // Reader EOF / pending_audit failure falls back cleanly to CLI store
        fail_pending_audit(&host.pending_audit);
        host.clear_session();
        host.record_audit_event(AuditAppendRequest {
            cmd_id: "cold-append-1".into(),
            command_text: "cold".into(),
            voiceprint_status: VoiceprintAuditStatus::Failed,
            voiceprint_score: None,
            handled_by: "voiceprint_gate".into(),
            action: "voiceprint_check".into(),
            outcome: AuditOutcomeKind::Rejected,
            reply_text: "Rejected".into(),
            error_code: None,
        });
        assert_eq!(fallback.appends.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn ws_audit_transport_failures_and_app_error_behave_cleanly() {
        use crate::ipc::{AuditErrorPayload, AuditAppendResultPayload};
        use crate::settings::audit::{
            AuditAppendRequest, AuditLogPage, AuditLogQuery, AuditLogStore, AuditOutcomeKind,
            AuditPurgeRequest, AuditPurgeResult, AuditPurgeScope, VoiceprintAuditStatus,
        };
        use std::sync::atomic::AtomicUsize;

        struct CountingStore {
            queries: AtomicUsize,
            purges: AtomicUsize,
            appends: AtomicUsize,
        }
        impl AuditLogStore for CountingStore {
            fn query_entries(&self, _: &AuditLogQuery) -> Result<AuditLogPage, SettingsError> {
                self.queries.fetch_add(1, Ordering::SeqCst);
                Ok(AuditLogPage {
                    entries: vec![],
                    total_count: 0,
                })
            }
            fn purge_entries(&self, req: &AuditPurgeRequest) -> Result<AuditPurgeResult, SettingsError> {
                self.purges.fetch_add(1, Ordering::SeqCst);
                Ok(AuditPurgeResult {
                    scope: req.scope,
                    deleted: 0,
                })
            }
            fn append_entry(&self, _: &AuditAppendRequest) -> Result<(), SettingsError> {
                self.appends.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        struct FailingSender;
        impl IpcSender for FailingSender {
            fn send(&self, _: &IpcOutbound) -> Result<(), IpcError> {
                Err(IpcError::Transport("broken pipe".into()))
            }
        }

        let fallback = Arc::new(CountingStore {
            queries: AtomicUsize::new(0),
            purges: AtomicUsize::new(0),
            appends: AtomicUsize::new(0),
        });
        struct UnusedTransport;
        impl IpcTransport for UnusedTransport {
            fn connect(&self, _: u16, _: &str) -> Result<(Arc<dyn IpcSender>, Box<dyn IpcReceiver>), IpcError> {
                Err(IpcError::Transport("unused".into()))
            }
        }
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(UnusedTransport), Arc::new(FakeHudHost::new()))
                .with_audit_store(fallback.clone()),
        );
        *host.session_sender.lock().unwrap() = Some(Arc::new(FailingSender));

        let sample_append = AuditAppendRequest {
            cmd_id: "tx-fail-1".into(),
            command_text: "test".into(),
            voiceprint_status: VoiceprintAuditStatus::Failed,
            voiceprint_score: None,
            handled_by: "voiceprint_gate".into(),
            action: "voiceprint_check".into(),
            outcome: AuditOutcomeKind::Rejected,
            reply_text: "Rejected".into(),
            error_code: None,
        };
        assert!(host.query_audit_logs(&AuditLogQuery::default()).is_ok());
        assert!(host
            .purge_audit_logs(&AuditPurgeRequest {
                scope: AuditPurgeScope::All,
                start_at: None,
                end_at: None,
            })
            .is_ok());
        host.record_audit_event(sample_append.clone());
        assert_eq!(fallback.queries.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.purges.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.appends.load(Ordering::SeqCst), 1);
        assert!(host.pending_audit.lock().unwrap().is_empty());

        // ok=false on AuditAppendResult falls back; audit.error on AuditQuery surfaces without CLI fallback
        struct ScriptedSender {
            pending: PendingAuditWaiters,
        }
        impl IpcSender for ScriptedSender {
            fn send(&self, msg: &IpcOutbound) -> Result<(), IpcError> {
                match msg {
                    IpcOutbound::AuditAppend { id, .. } => {
                        if let Some(tx) = self.pending.lock().unwrap().remove(id) {
                            let _ = tx.send(Ok(AuditRpcResponse::Append {
                                ok: AuditAppendResultPayload {
                                    id: id.clone(),
                                    ok: false,
                                }
                                .ok,
                            }));
                        }
                    }
                    IpcOutbound::AuditQuery { id, .. } => {
                        if let Some(tx) = self.pending.lock().unwrap().remove(id) {
                            let _ = tx.send(Err(AuditRpcFailure::AppError(
                                AuditErrorPayload {
                                    id: id.clone(),
                                    error: "bad timestamp".into(),
                                }
                                .error,
                            )));
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
        }
        *host.session_sender.lock().unwrap() = Some(Arc::new(ScriptedSender {
            pending: host.pending_audit.clone(),
        }));
        host.record_audit_event(sample_append);
        assert_eq!(fallback.appends.load(Ordering::SeqCst), 2);
        let q_err = host.query_audit_logs(&AuditLogQuery::default()).unwrap_err();
        assert!(matches!(q_err, HostError::Protocol(msg) if msg.contains("bad timestamp")));
        assert_eq!(fallback.queries.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn host_tier1_tools_end_to_end_with_real_python_sidecar_and_confirmation_gate() {
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::os_tools::apps::{AppManagerAdapter, LaunchAppOptions, RunningAppInfo};
        use crate::os_tools::executor::NativeOsToolExecutor;
        use crate::os_tools::files::{FileManagerAdapter, FileMetadataInfo, ImageConvertOptions};
        use crate::os_tools::secure_input::{SecureInputGuard, SecureInputState};
        use crate::os_tools::utilities::{NotificationBackend, NotificationDelivery, NotificationRequest, UtilityAdapter};
        use crate::os_tools::windows::{ScreenRect, SnapPreset, SpacesView, WindowInfo, WindowManagerAdapter, WindowTarget};
        use crate::os_tools::OsToolError;
        use crate::safety::{DeviceAuthError, DeviceAuthenticator};
        use crate::settings::audit::{AuditLogQuery, SidecarCliAuditStore};
        use crate::settings::{LlmSlotConfig, ProviderId};
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        struct StubAppAdapter(Mutex<Vec<String>>);
        impl AppManagerAdapter for StubAppAdapter {
            fn launch_app(&self, opts: &LaunchAppOptions) -> Result<String, OsToolError> {
                let name = opts.app_name.clone().unwrap_or_else(|| "Safari".to_string());
                self.0.lock().unwrap().push(format!("launch:{name}"));
                Ok(name)
            }
            fn quit_app(&self, app_name: Option<&str>, _: Option<&str>, _: Option<i32>, force: bool) -> Result<String, OsToolError> {
                let name = app_name.unwrap_or("App").to_string();
                self.0.lock().unwrap().push(format!("quit:{name}:force={force}"));
                Ok(name)
            }
            fn set_app_visible(&self, n: &str, _: bool) -> Result<String, OsToolError> { Ok(n.to_string()) }
            fn hide_other_apps(&self, _: Option<&str>) -> Result<usize, OsToolError> { Ok(0) }
            fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> { Ok(vec![]) }
            fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> { Ok(None) }
            fn list_installed_apps(&self, _: Option<&str>) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn list_login_items(&self) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn add_login_item(&self, p: &str, _: bool) -> Result<String, OsToolError> { Ok(p.to_string()) }
            fn remove_login_item(&self, n: &str) -> Result<String, OsToolError> { Ok(n.to_string()) }
        }

        struct StubWindowAdapter(Mutex<Vec<String>>);
        impl WindowManagerAdapter for StubWindowAdapter {
            fn list_windows(&self, _: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> { Ok(vec![]) }
            fn focus_window(&self, target: &WindowTarget) -> Result<String, OsToolError> {
                Ok(target.app_name.clone().unwrap_or_else(|| "Safari".to_string()))
            }
            fn snap_window(&self, target: &WindowTarget, preset: SnapPreset) -> Result<String, OsToolError> {
                let app = target.app_name.clone().unwrap_or_else(|| "Frontmost".to_string());
                self.0.lock().unwrap().push(format!("{app}:{}", preset.label()));
                Ok(app)
            }
            fn move_resize_window(&self, target: &WindowTarget, _: ScreenRect) -> Result<String, OsToolError> {
                Ok(target.app_name.clone().unwrap_or_else(|| "Safari".to_string()))
            }
            fn tile_two_up(&self, a: &str, b: &str) -> Result<(String, String), OsToolError> {
                Ok((a.to_string(), b.to_string()))
            }
            fn set_minimized(&self, target: &WindowTarget, _: bool) -> Result<String, OsToolError> {
                Ok(target.app_name.clone().unwrap_or_else(|| "Safari".to_string()))
            }
            fn close_window(&self, target: &WindowTarget) -> Result<String, OsToolError> {
                Ok(target.app_name.clone().unwrap_or_else(|| "Safari".to_string()))
            }
            fn toggle_fullscreen(&self, target: &WindowTarget) -> Result<(String, bool), OsToolError> {
                Ok((target.app_name.clone().unwrap_or_else(|| "Safari".to_string()), true))
            }
            fn trigger_spaces_view(&self, v: SpacesView) -> Result<SpacesView, OsToolError> { Ok(v) }
            fn set_stage_manager(&self, e: bool) -> Result<bool, OsToolError> { Ok(e) }
        }

        struct StubFileAdapter;
        impl FileManagerAdapter for StubFileAdapter {
            fn search_files(&self, _: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn file_metadata(&self, p: &str) -> Result<FileMetadataInfo, OsToolError> {
                Ok(FileMetadataInfo { path: p.to_string(), is_dir: false, size_bytes: 0, modified_epoch_secs: None, kind: None })
            }
            fn open_path(&self, p: &str, _: Option<&str>) -> Result<String, OsToolError> { Ok(p.to_string()) }
            fn reveal_in_finder(&self, p: &str) -> Result<String, OsToolError> { Ok(p.to_string()) }
            fn create_folder(&self, _: Option<&str>, n: &str) -> Result<String, OsToolError> { Ok(n.to_string()) }
            fn copy_path(&self, _: &str, d: &str, _: bool) -> Result<String, OsToolError> { Ok(d.to_string()) }
            fn move_or_rename(&self, _: &str, d: &str) -> Result<String, OsToolError> { Ok(d.to_string()) }
            fn trash_paths(&self, p: &[String]) -> Result<Vec<String>, OsToolError> { Ok(p.to_vec()) }
            fn empty_trash(&self) -> Result<String, OsToolError> { Ok("emptied".to_string()) }
            fn compress_paths(&self, _: &[String], o: &str, _: bool) -> Result<String, OsToolError> { Ok(o.to_string()) }
            fn convert_image(&self, o: &ImageConvertOptions) -> Result<String, OsToolError> { Ok(o.output_path.clone()) }
            fn convert_document(&self, _: &str, f: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> { Ok(f.to_string()) }
        }

        struct StubUtilAdapter;
        impl UtilityAdapter for StubUtilAdapter {
            fn read_clipboard(&self) -> Result<Option<String>, OsToolError> { Ok(Some("hello".to_string())) }
            fn write_clipboard(&self, _: &str) -> Result<(), OsToolError> { Ok(()) }
            fn send_notification(&self, _: &NotificationRequest) -> Result<NotificationDelivery, OsToolError> {
                Ok(NotificationDelivery { backend: NotificationBackend::UserNotifications("com.ultron.assistant".to_string()) })
            }
        }

        struct ClearGuard;
        impl SecureInputGuard for ClearGuard {
            fn check(&self) -> SecureInputState { SecureInputState::Clear }
        }

        struct OkAuth;
        impl DeviceAuthenticator for OkAuth {
            fn authenticate_owner(&self, _: &str) -> Result<(), DeviceAuthError> { Ok(()) }
        }

        fn tool_completion_json(name: &str, args: serde_json::Value) -> String {
            serde_json::json!({
                "id": "chatcmpl-rust-e2e",
                "object": "chat.completion",
                "created": 1_700_000_000,
                "model": "stub-model",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": args.to_string(),
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            }).to_string()
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stub_port = listener.local_addr().unwrap().port();
        let bodies = std::collections::VecDeque::from([
            tool_completion_json("open_application", serde_json::json!({"app_name": "Safari"})),
            tool_completion_json("manage_window", serde_json::json!({"action": "snap_left", "app_name": "Safari"})),
            tool_completion_json("quit_application", serde_json::json!({"app_name": "Chrome", "force": true})),
        ]);
        let bodies_mutex = Arc::new(Mutex::new(bodies));
        let server_bodies = bodies_mutex.clone();
        let server_stop = Arc::new(AtomicBool::new(false));
        let stop_flag = server_stop.clone();
        listener.set_nonblocking(true).unwrap();
        let srv_handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 1024];
                        let mut header_end = None;
                        while header_end.is_none() {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
                                }
                            }
                        }
                        if let Some(hend) = header_end {
                            let hdr = String::from_utf8_lossy(&buf[..hend]);
                            let content_len = hdr
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        v.trim().parse::<usize>().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);
                            let total_needed = hend + 4 + content_len;
                            while buf.len() < total_needed {
                                match stream.read(&mut chunk) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                                }
                            }
                        }
                        let body = server_bodies
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| "{}".to_string());
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let uniq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("ultron-tier1-e2e-{uniq}"));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("memory.db");

        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings.set_provider_api_key(ProviderId::Custom, "sk-stub-key").unwrap();
        let base_url = format!("http://127.0.0.1:{stub_port}/v1");
        settings
            .update_slots(
                LlmSlotConfig {
                    provider: ProviderId::Custom,
                    model: "stub-router".to_string(),
                    base_url: Some(base_url.clone()),
                },
                LlmSlotConfig {
                    provider: ProviderId::Custom,
                    model: "stub-vision".to_string(),
                    base_url: Some(base_url),
                },
            )
            .unwrap();

        let (sidecar_dir, python_bin) = crate::sidecar::PythonSidecarLauncher::discover_paths().unwrap();
        let launcher = Arc::new(dev_sidecar_launcher().with_memory_db_path(db_path.clone()));
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(3),
            Arc::new(OkAuth),
        ));
        let apps = Arc::new(StubAppAdapter(Mutex::new(Vec::new())));
        let windows = Arc::new(StubWindowAdapter(Mutex::new(Vec::new())));
        let tier1 = Arc::new(NativeOsToolExecutor::new(
            apps.clone(),
            windows.clone(),
            Arc::new(StubFileAdapter),
            Arc::new(StubUtilAdapter),
            None,
            Arc::new(ClearGuard),
        ));

        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), hud.clone())
                .with_settings(settings)
                .with_audit_store(Arc::new(SidecarCliAuditStore::with_paths(
                    db_path,
                    sidecar_dir,
                    python_bin,
                )))
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(tier1),
        );

        // 1. Safe EN command runs immediately without Confirmation Gate
        let res_open = host.issue_command("Open Safari").expect("open Safari");
        assert_eq!(res_open.tool_name.as_deref(), Some("open_application"));
        assert_eq!(res_open.reply, "Opened Safari.");
        assert_eq!(*apps.0.lock().unwrap(), vec!["launch:Safari"]);

        // 2. Safe AR command runs immediately and replies in pure Arabic
        let res_win = host
            .issue_command("رتب نافذة Safari على اليسار")
            .expect("snap Safari in Arabic");
        assert_eq!(res_win.language, "ar");
        assert_eq!(res_win.reply, "تمت محاذاة نافذة Safari إلى النصف الأيسر.");
        assert_eq!(*windows.0.lock().unwrap(), vec!["Safari:left half"]);

        // 3. Sensitive Force Quit triggers Confirmation Gate, confirms via strict voice, and records verified_strict
        let cmd_host = host.clone();
        let fq_handle = std::thread::spawn(move || cmd_host.issue_command("Force quit Chrome"));
        let dl = std::time::Instant::now() + Duration::from_secs(5);
        let action_id = loop {
            if let Some(pending) = engine.active_pending() {
                break pending.action_id;
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for force quit confirmation");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(engine
            .submit_strict_voice(Some(&action_id), true, false)
            .unwrap());
        let res_fq = fq_handle.join().unwrap().expect("force quit completes");
        assert_eq!(res_fq.reply, "Force quit Chrome.");
        assert_eq!(
            *apps.0.lock().unwrap(),
            vec!["launch:Safari", "quit:Chrome:force=true"]
        );

        let audit = host
            .query_audit_logs(&AuditLogQuery {
                tool_name: Some("quit_application".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(audit.total_count, 1);
        assert_eq!(audit.entries[0].voiceprint_status, "verified_strict");

        host.shutdown().expect("clean shutdown");
        server_stop.store(true, Ordering::SeqCst);
        let _ = srv_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn domains_4_to_8_confirmation_gate_and_category_lock_enforced_by_rust() {
        use crate::safety::{
            CategoryLock, CategoryLocks, ConfirmationGateEngine, DeviceAuthError,
            DeviceAuthenticator, GateOutcome,
        };
        struct GateTestAuth;
        impl DeviceAuthenticator for GateTestAuth {
            fn authenticate_owner(&self, _reason: &str) -> Result<(), DeviceAuthError> {
                Ok(())
            }
        }
        let engine = ConfirmationGateEngine::with_timeout(
            Duration::from_millis(40),
            Arc::new(GateTestAuth),
        );
        let mut locks = CategoryLocks::default();
        locks.set_locked(CategoryLock::SystemAndSecurity, true);

        // 1. Sensitive restart blocked when SystemAndSecurity Category Lock is active
        let restart_req = OsToolRequest {
            request_id: "sys-1".to_string(),
            tool_name: "set_system_setting".to_string(),
            operation: Some("restart".to_string()),
            action_label: "Restart Mac".to_string(),
            arguments: Some(serde_json::json!({"setting": "restart"})),
            ..Default::default()
        };
        let restart_outcome = engine.evaluate_and_wait(
            &restart_req.to_action_target(),
            "Restart Mac",
            &locks,
            false,
            |_| {},
        );
        assert!(matches!(
            restart_outcome,
            GateOutcome::CategoryLocked {
                category: CategoryLock::SystemAndSecurity,
                ..
            }
        ));

        // 2. toggle_wifi and record_screen are also gated under SystemAndSecurity
        for (tool, op, args) in [
            (
                "manage_network",
                "toggle_wifi",
                serde_json::json!({"operation": "toggle_wifi", "enabled": false}),
            ),
            (
                "media_control",
                "record_screen",
                serde_json::json!({"action": "record_screen"}),
            ),
        ] {
            let req = OsToolRequest {
                request_id: op.to_string(),
                tool_name: tool.to_string(),
                operation: Some(op.to_string()),
                action_label: op.to_string(),
                arguments: Some(args),
                ..Default::default()
            };
            let outcome = engine.evaluate_and_wait(
                &req.to_action_target(),
                op,
                &locks,
                false,
                |_| {},
            );
            assert!(matches!(
                outcome,
                GateOutcome::CategoryLocked {
                    category: CategoryLock::SystemAndSecurity,
                    ..
                }
            ));
        }

        // 3. Calendar invite escalates to MessagingAndEmail and times out safely if unconfirmed
        let unlocked = CategoryLocks::default();
        let invite_req = OsToolRequest {
            request_id: "cal-inv".to_string(),
            tool_name: "calendar_and_reminders".to_string(),
            operation: Some("create_event".to_string()),
            action_label: "Create team meeting".to_string(),
            arguments: Some(serde_json::json!({
                "operation": "create_event",
                "title": "Team Sync",
                "attendees": ["bob@example.com"]
            })),
            ..Default::default()
        };
        let mut seen_category = None;
        let inv_outcome = engine.evaluate_and_wait(
            &invite_req.to_action_target(),
            "Create meeting with invitees",
            &unlocked,
            false,
            |p| seen_category = Some(p.category),
        );
        assert_eq!(seen_category, Some(CategoryLock::MessagingAndEmail));
        assert!(matches!(inv_outcome, GateOutcome::TimedOut { .. }));

        // 4. Safe tools (lock_screen, speed_test, search_contacts, personal create_event) bypass Gate
        for (tool, op, args) in [
            ("set_system_setting", "lock_screen", serde_json::json!({"setting": "lock_screen"})),
            ("manage_network", "speed_test", serde_json::json!({"operation": "speed_test"})),
            ("calendar_and_reminders", "create_event", serde_json::json!({"operation": "create_event", "title": "Solo focus"})),
            ("manage_contacts", "search_contacts", serde_json::json!({"operation": "search_contacts", "query": "Alice"})),
        ] {
            let req = OsToolRequest {
                request_id: format!("safe-{op}"),
                tool_name: tool.to_string(),
                operation: Some(op.to_string()),
                action_label: op.to_string(),
                arguments: Some(args),
                ..Default::default()
            };
            let res = engine.evaluate_and_wait(
                &req.to_action_target(),
                op,
                &unlocked,
                false,
                |_| panic!("Safe tool {tool}:{op} must not trigger Confirmation Gate"),
            );
            assert_eq!(res, GateOutcome::SafeAllowed);
        }
    }

    #[test]
    fn host_e2e_ws_voice_confirmation_intent_and_disambiguation_with_real_python_sidecar() {
        use crate::audio::voiceprint::{
            LazyVoiceprintVerifier, VoiceprintEmbedder, VoiceprintGate, VoiceprintModelFactory,
            VoiceprintProfileStore, WESPEAKER_EMBEDDING_DIM,
        };
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::os_tools::communication::{
            CallKind, CommunicationAdapter, ContactInfo, CreateContactInput, EmailDraftInput,
            EmailSummary, MessageService,
        };
        use crate::os_tools::files::{
            FileManagerAdapter, FileMetadataInfo, ImageConvertOptions,
        };
        use crate::os_tools::secure_input::{SecureInputGuard, SecureInputState};
        use crate::os_tools::utilities::{
            NotificationBackend, NotificationDelivery, NotificationRequest, UtilityAdapter,
        };
        use crate::os_tools::windows::{ScreenRect, SnapPreset, SpacesView, WindowInfo, WindowManagerAdapter, WindowTarget};
        use crate::os_tools::apps::{AppManagerAdapter, LaunchAppOptions, RunningAppInfo};
        use crate::os_tools::executor::NativeOsToolExecutor;
        use crate::os_tools::OsToolError;
        use crate::safety::{CategoryLock, DeviceAuthError, DeviceAuthenticator};
        use crate::settings::{
            ApiKeyProvider, ByokSettingsManager, LlmSlotConfig, ProviderId, SttConfig,
            SttProviderId,
        };
        use crate::settings::audit::{AuditLogQuery, SidecarCliAuditStore};
        use crate::sidecar::SystemClock;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        struct StubAppAdapter(Mutex<Vec<String>>);
        impl AppManagerAdapter for StubAppAdapter {
            fn launch_app(&self, opts: &LaunchAppOptions) -> Result<String, OsToolError> {
                Ok(opts.app_name.clone().unwrap_or_default())
            }
            fn quit_app(&self, app_name: Option<&str>, _: Option<&str>, _: Option<i32>, force: bool) -> Result<String, OsToolError> {
                let name = app_name.unwrap_or("App").to_string();
                self.0.lock().unwrap().push(format!("quit:{name}:force={force}"));
                Ok(name)
            }
            fn set_app_visible(&self, n: &str, _: bool) -> Result<String, OsToolError> { Ok(n.to_string()) }
            fn hide_other_apps(&self, _: Option<&str>) -> Result<usize, OsToolError> { Ok(0) }
            fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> { Ok(vec![]) }
            fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> { Ok(None) }
            fn list_installed_apps(&self, _: Option<&str>) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn list_login_items(&self) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn add_login_item(&self, p: &str, _: bool) -> Result<String, OsToolError> { Ok(p.to_string()) }
            fn remove_login_item(&self, n: &str) -> Result<String, OsToolError> { Ok(n.to_string()) }
        }

        struct StubWindowAdapter;
        impl WindowManagerAdapter for StubWindowAdapter {
            fn list_windows(&self, _: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> { Ok(vec![]) }
            fn focus_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn snap_window(&self, _: &WindowTarget, _: SnapPreset) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn move_resize_window(&self, _: &WindowTarget, _: ScreenRect) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn tile_two_up(&self, a: &str, b: &str) -> Result<(String, String), OsToolError> { Ok((a.into(), b.into())) }
            fn set_minimized(&self, _: &WindowTarget, _: bool) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn close_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn toggle_fullscreen(&self, _: &WindowTarget) -> Result<(String, bool), OsToolError> { Ok(("Safari".into(), true)) }
            fn trigger_spaces_view(&self, v: SpacesView) -> Result<SpacesView, OsToolError> { Ok(v) }
            fn set_stage_manager(&self, e: bool) -> Result<bool, OsToolError> { Ok(e) }
        }

        struct MultiFileAdapter(Mutex<Vec<String>>);
        impl FileManagerAdapter for MultiFileAdapter {
            fn search_files(&self, _: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> {
                Ok(vec![
                    "/Users/owner/Documents/Draft report notes.txt".to_string(),
                    "/Users/owner/Documents/report.pdf".to_string(),
                ])
            }
            fn file_metadata(&self, p: &str) -> Result<FileMetadataInfo, OsToolError> {
                Ok(FileMetadataInfo { path: p.to_string(), is_dir: false, size_bytes: 10, modified_epoch_secs: None, kind: None })
            }
            fn open_path(&self, p: &str, _: Option<&str>) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(p.to_string());
                Ok(p.to_string())
            }
            fn reveal_in_finder(&self, p: &str) -> Result<String, OsToolError> { Ok(p.to_string()) }
            fn create_folder(&self, _: Option<&str>, n: &str) -> Result<String, OsToolError> { Ok(n.to_string()) }
            fn copy_path(&self, _: &str, d: &str, _: bool) -> Result<String, OsToolError> { Ok(d.to_string()) }
            fn move_or_rename(&self, _: &str, d: &str) -> Result<String, OsToolError> { Ok(d.to_string()) }
            fn trash_paths(&self, p: &[String]) -> Result<Vec<String>, OsToolError> { Ok(p.to_vec()) }
            fn empty_trash(&self) -> Result<String, OsToolError> { Ok("emptied".to_string()) }
            fn compress_paths(&self, _: &[String], o: &str, _: bool) -> Result<String, OsToolError> { Ok(o.to_string()) }
            fn convert_image(&self, o: &ImageConvertOptions) -> Result<String, OsToolError> { Ok(o.output_path.clone()) }
            fn convert_document(&self, _: &str, f: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> { Ok(f.to_string()) }
        }

        struct StubUtilAdapter;
        impl UtilityAdapter for StubUtilAdapter {
            fn read_clipboard(&self) -> Result<Option<String>, OsToolError> { Ok(None) }
            fn write_clipboard(&self, _: &str) -> Result<(), OsToolError> { Ok(()) }
            fn send_notification(&self, _: &NotificationRequest) -> Result<NotificationDelivery, OsToolError> {
                Ok(NotificationDelivery { backend: NotificationBackend::UserNotifications("com.ultron.assistant".to_string()) })
            }
        }

        struct MultiCommAdapter {
            deleted_contacts: Mutex<Vec<String>>,
            deleted_emails: Mutex<Vec<String>>,
        }
        impl CommunicationAdapter for MultiCommAdapter {
            fn search_contacts(&self, query: &str, _: usize) -> Result<Vec<ContactInfo>, OsToolError> {
                if query.eq_ignore_ascii_case("Ahmed") {
                    Ok(vec![
                        ContactInfo {
                            identifier: "cid-1".into(),
                            full_name: "Ahmed Ali".into(),
                            phones: vec!["+20100111222".into()],
                            emails: vec![],
                            organization: None,
                        },
                        ContactInfo {
                            identifier: "cid-2".into(),
                            full_name: "Ahmed Hassan".into(),
                            phones: vec![],
                            emails: vec!["ahmed.h@example.com".into()],
                            organization: None,
                        },
                    ])
                } else {
                    Ok(vec![])
                }
            }
            fn find_contact_by_id(&self, cid: &str) -> Result<Option<ContactInfo>, OsToolError> {
                Ok(if cid == "cid-2" {
                    Some(ContactInfo {
                        identifier: "cid-2".into(),
                        full_name: "Ahmed Hassan".into(),
                        phones: vec![],
                        emails: vec!["ahmed.h@example.com".into()],
                        organization: None,
                    })
                } else {
                    None
                })
            }
            fn create_contact(&self, _: &CreateContactInput) -> Result<ContactInfo, OsToolError> { unreachable!() }
            fn delete_contact(&self, q: &str) -> Result<String, OsToolError> {
                self.deleted_contacts.lock().unwrap().push(format!("query:{q}"));
                Ok(q.to_string())
            }
            fn delete_contact_by_id(&self, cid: &str) -> Result<String, OsToolError> {
                self.deleted_contacts.lock().unwrap().push(cid.to_string());
                Ok("Ahmed Hassan".to_string())
            }
            fn send_message(&self, r: &str, _: &str, _: MessageService) -> Result<String, OsToolError> { Ok(r.into()) }
            fn open_chat(&self, r: &str, _: Option<&str>) -> Result<String, OsToolError> { Ok(r.into()) }
            fn list_unread_emails(&self, _: usize) -> Result<Vec<EmailSummary>, OsToolError> { Ok(vec![]) }
            fn search_emails(&self, q: &str, _: usize) -> Result<Vec<EmailSummary>, OsToolError> {
                if q.eq_ignore_ascii_case("Invoice") {
                    Ok(vec![
                        EmailSummary {
                            message_id: Some("9001".into()),
                            sender: "billing@acme.com".into(),
                            subject: "Q3 Invoice".into(),
                            date_received: Some("Dec 1, 2026".into()),
                        },
                        EmailSummary {
                            message_id: Some("9002".into()),
                            sender: "finance@globex.com".into(),
                            subject: "Q4 Invoice".into(),
                            date_received: Some("Dec 15, 2026".into()),
                        },
                    ])
                } else {
                    Ok(vec![])
                }
            }
            fn find_email_by_id(&self, mid: &str) -> Result<Option<EmailSummary>, OsToolError> {
                Ok(if mid == "9002" {
                    Some(EmailSummary {
                        message_id: Some("9002".into()),
                        sender: "finance@globex.com".into(),
                        subject: "Q4 Invoice".into(),
                        date_received: Some("Dec 15, 2026".into()),
                    })
                } else {
                    None
                })
            }
            fn draft_email(&self, i: &EmailDraftInput) -> Result<String, OsToolError> { Ok(i.recipient.clone()) }
            fn send_email(&self, i: &EmailDraftInput) -> Result<String, OsToolError> { Ok(i.recipient.clone()) }
            fn flag_or_mark_email(&self, s: &str, _: Option<bool>, _: Option<bool>) -> Result<String, OsToolError> { Ok(s.into()) }
            fn delete_email(&self, s: &str) -> Result<String, OsToolError> {
                self.deleted_emails.lock().unwrap().push(format!("query:{s}"));
                Ok(s.into())
            }
            fn delete_email_by_id(&self, mid: &str) -> Result<String, OsToolError> {
                self.deleted_emails.lock().unwrap().push(mid.to_string());
                Ok("Q4 Invoice".into())
            }
            fn place_call(&self, r: &str, _: CallKind) -> Result<String, OsToolError> { Ok(r.into()) }
        }

        struct ClearGuard;
        impl SecureInputGuard for ClearGuard {
            fn check(&self) -> SecureInputState { SecureInputState::Clear }
        }
        struct OkAuth;
        impl DeviceAuthenticator for OkAuth {
            fn authenticate_owner(&self, _: &str) -> Result<(), DeviceAuthError> { Ok(()) }
        }
        struct OwnerEmbedder(Vec<f32>);
        impl VoiceprintEmbedder for OwnerEmbedder {
            fn embed_pcm_i16(&mut self, _: &[i16]) -> Result<Vec<f32>, AudioError> {
                Ok(self.0.clone())
            }
        }
        struct OwnerFactory(Vec<f32>);
        impl VoiceprintModelFactory for OwnerFactory {
            fn load(&self) -> Result<Box<dyn VoiceprintEmbedder>, AudioError> {
                Ok(Box::new(OwnerEmbedder(self.0.clone())))
            }
            fn is_available(&self) -> bool { true }
        }

        struct SttBaseUrlTransport {
            inner: TungsteniteIpcTransport,
            stt_base_url: String,
        }
        struct SttBaseUrlSender {
            inner: Arc<dyn IpcSender>,
            stt_base_url: String,
        }
        impl IpcSender for SttBaseUrlSender {
            fn send(&self, message: &IpcOutbound) -> Result<(), IpcError> {
                match message {
                    IpcOutbound::ConfigSync {
                        fast_router,
                        vision_computer_use,
                        stt,
                        tts,
                        capabilities,
                        session_timeout_seconds,
                        computer_use_step_limit,
                    } => {
                        let mut stt_mod = (**stt).clone();
                        stt_mod.base_url = Some(self.stt_base_url.clone());
                        self.inner.send(&IpcOutbound::ConfigSync {
                            fast_router: fast_router.clone(),
                            vision_computer_use: vision_computer_use.clone(),
                            stt: Box::new(stt_mod),
                            tts: tts.clone(),
                            capabilities: capabilities.clone(),
                            session_timeout_seconds: *session_timeout_seconds,
                            computer_use_step_limit: *computer_use_step_limit,
                        })
                    }
                    other => self.inner.send(other),
                }
            }
        }
        impl IpcTransport for SttBaseUrlTransport {
            fn connect(&self, port: u16, token: &str) -> Result<IpcConnection, IpcError> {
                let (tx, rx) = self.inner.connect(port, token)?;
                Ok((
                    Arc::new(SttBaseUrlSender {
                        inner: tx,
                        stt_base_url: self.stt_base_url.clone(),
                    }),
                    rx,
                ))
            }
        }

        fn tool_completion_json(name: &str, args: serde_json::Value) -> String {
            serde_json::json!({
                "id": "chatcmpl-rust-e2e",
                "object": "chat.completion",
                "created": 1_700_000_000,
                "model": "stub-model",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": args.to_string(),
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            }).to_string()
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stub_port = listener.local_addr().unwrap().port();
        let llm_bodies = Arc::new(Mutex::new(std::collections::VecDeque::from([
            tool_completion_json("quit_application", serde_json::json!({"app_name": "Chrome", "force": true})),
            tool_completion_json("quit_application", serde_json::json!({"app_name": "Chrome", "force": true})),
            tool_completion_json("search_files", serde_json::json!({"query": "report", "open_after_find": true})),
            tool_completion_json("manage_contacts", serde_json::json!({"operation": "delete_contact", "query": "Ahmed"})),
            tool_completion_json("manage_contacts", serde_json::json!({"operation": "delete_contact", "contact_id": "cid-2", "query": "Ahmed Hassan"})),
            tool_completion_json("send_message", serde_json::json!({"operation": "delete_email", "query": "Invoice"})),
            tool_completion_json("send_message", serde_json::json!({"operation": "delete_email", "message_id": "9002"})),
        ])));
        let stt_bodies = Arc::new(Mutex::new(std::collections::VecDeque::from([
            serde_json::json!({"text": "Wait, what?", "language": "english"}).to_string(),
            serde_json::json!({"text": "No, cancel.", "language": "english"}).to_string(),
            serde_json::json!({"text": "Yes, confirm.", "language": "english"}).to_string(),
            serde_json::json!({"text": "Yes, confirm.", "language": "english"}).to_string(),
            serde_json::json!({"text": "No, cancel.", "language": "english"}).to_string(),
        ])));
        let llm_q = llm_bodies.clone();
        let stt_q = stt_bodies.clone();
        let server_stop = Arc::new(AtomicBool::new(false));
        let stop_flag = server_stop.clone();
        listener.set_nonblocking(true).unwrap();
        let srv_handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 2048];
                        let mut header_end = None;
                        while header_end.is_none() {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
                                }
                            }
                        }
                        let mut req_line = String::new();
                        if let Some(hend) = header_end {
                            let hdr = String::from_utf8_lossy(&buf[..hend]);
                            req_line = hdr.lines().next().unwrap_or("").to_string();
                            let content_len = hdr
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        v.trim().parse::<usize>().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);
                            let total_needed = hend + 4 + content_len;
                            while buf.len() < total_needed {
                                match stream.read(&mut chunk) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                                }
                            }
                        }
                        let body = if req_line.contains("/audio/transcriptions") {
                            stt_q.lock().unwrap().pop_front().unwrap_or_else(|| "{}".to_string())
                        } else {
                            llm_q.lock().unwrap().pop_front().unwrap_or_else(|| "{}".to_string())
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let uniq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("ultron-e2e-bugs-{uniq}"));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("memory.db");
        let vp_path = dir.join("voiceprint.json");

        let mut owner_vec = vec![0.0f32; WESPEAKER_EMBEDDING_DIM];
        owner_vec[0] = 1.0;
        let vp_store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        vp_store
            .enroll_embeddings(&[owner_vec.clone(), owner_vec.clone(), owner_vec.clone()], true)
            .unwrap();
        let vp_gate = Arc::new(VoiceprintGate::new(
            vp_store,
            Arc::new(LazyVoiceprintVerifier::new(Arc::new(OwnerFactory(owner_vec)))),
            3,
        ));

        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings.set_provider_api_key(ApiKeyProvider::Custom, "sk-stub-llm").unwrap();
        settings.set_provider_api_key(ApiKeyProvider::Openai, "sk-stub-stt").unwrap();
        let llm_base_url = format!("http://127.0.0.1:{stub_port}/v1");
        let stt_base_url = format!("http://127.0.0.1:{stub_port}/v1/audio/transcriptions");
        settings
            .update_slots(
                LlmSlotConfig {
                    provider: ProviderId::Custom,
                    model: "stub-router".to_string(),
                    base_url: Some(llm_base_url.clone()),
                },
                LlmSlotConfig {
                    provider: ProviderId::Custom,
                    model: "stub-vision".to_string(),
                    base_url: Some(llm_base_url),
                },
            )
            .unwrap();
        settings
            .update_speech(
                SttConfig {
                    provider: SttProviderId::Openai,
                    model: "whisper-large-v3-turbo".to_string(),
                },
                crate::settings::TtsConfig::default(),
            )
            .unwrap();

        let (sidecar_dir, python_bin) = crate::sidecar::PythonSidecarLauncher::discover_paths().unwrap();
        let launcher = Arc::new(dev_sidecar_launcher().with_memory_db_path(db_path.clone()));
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(6),
            Arc::new(OkAuth),
        ));
        let apps = Arc::new(StubAppAdapter(Mutex::new(Vec::new())));
        let files = Arc::new(MultiFileAdapter(Mutex::new(Vec::new())));
        let comm = Arc::new(MultiCommAdapter {
            deleted_contacts: Mutex::new(Vec::new()),
            deleted_emails: Mutex::new(Vec::new()),
        });
        let tier1 = Arc::new(
            NativeOsToolExecutor::new(
                apps.clone(),
                Arc::new(StubWindowAdapter),
                files.clone(),
                Arc::new(StubUtilAdapter),
                None,
                Arc::new(ClearGuard),
            )
            .with_communication(comm.clone()),
        );

        let host = Arc::new(
            UltronHost::new(
                sidecar,
                Arc::new(SttBaseUrlTransport {
                    inner: TungsteniteIpcTransport,
                    stt_base_url,
                }),
                hud,
            )
            .with_settings(settings)
            .with_audit_store(Arc::new(SidecarCliAuditStore::with_paths(
                db_path,
                sidecar_dir,
                python_bin,
            )))
            .with_voiceprint_gate(vp_gate)
            .with_confirmation_engine(engine.clone())
            .with_tool_executor(tier1),
        );

        let pcm = vec![400i16; 1_600];

        // --- Bug 1 E2E: Strict Voiceprint passed + Ambiguous -> stays pending; + "No, cancel." -> rejects ---
        let h1 = host.clone();
        let j1 = std::thread::spawn(move || h1.issue_command("Force quit Chrome"));
        let dl = std::time::Instant::now() + Duration::from_secs(10);
        let act1 = loop {
            if let Some(p) = engine.active_pending() {
                break p.action_id;
            }
            if j1.is_finished() {
                let res = j1.join().unwrap();
                panic!("j1 finished before entering confirmation gate: {res:?}");
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for j1 confirmation gate");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(!host.evaluate_voice_confirmation(&act1, &pcm).unwrap());
        assert!(engine.active_pending().is_some(), "Ambiguous phrase must keep gate active");
        assert!(!host.evaluate_voice_confirmation(&act1, &pcm).unwrap());
        let res1 = j1.join().unwrap().expect("rejected command completes");
        assert_eq!(res1.error_code.as_deref(), Some("confirmation_rejected"));
        assert!(apps.0.lock().unwrap().is_empty(), "spoken rejection must never quit Chrome");

        // --- Bug 1 E2E: Strict Voiceprint passed + "Yes, confirm." -> executes ---
        let h2 = host.clone();
        let j2 = std::thread::spawn(move || h2.issue_command("Force quit Chrome"));
        let dl = std::time::Instant::now() + Duration::from_secs(10);
        let act2 = loop {
            if let Some(p) = engine.active_pending() {
                break p.action_id;
            }
            if j2.is_finished() {
                let res = j2.join().unwrap();
                panic!("j2 finished before entering confirmation gate: {res:?}");
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for j2 confirmation gate");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(host.evaluate_voice_confirmation(&act2, &pcm).unwrap());
        let res2 = j2.join().unwrap().expect("confirmed command completes");
        assert_eq!(res2.reply, "Force quit Chrome.");
        assert_eq!(*apps.0.lock().unwrap(), vec!["quit:Chrome:force=true"]);

        let audit_fq = host
            .query_audit_logs(&AuditLogQuery {
                tool_name: Some("quit_application".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert!(audit_fq
            .entries
            .iter()
            .any(|e| e.voiceprint_status == "verified_strict"));

        // --- Bug 2 E2E (Safe rankable): search_files ranks & announces chosen report.pdf ---
        let res_search = host.issue_command("Open report").expect("search_files E2E");
        assert_eq!(res_search.chosen_target.as_deref(), Some("report.pdf"));
        assert!(res_search.reply.contains("report.pdf"));
        assert_eq!(
            *files.0.lock().unwrap(),
            vec!["/Users/owner/Documents/report.pdf"]
        );

        // --- Bug 2 E2E (Sensitive contact): Ambiguous -> Clarifying Question -> contact_id -> Gate shows exact target -> Confirm -> deletes cid-2 ---
        let res_c1 = host
            .issue_command("Delete contact Ahmed")
            .expect("ambiguous delete_contact returns clarifying question");
        assert_eq!(res_c1.action, "clarifying_question");
        assert!(res_c1.needs_follow_up);
        assert!(res_c1.reply.contains("Ahmed Ali"));
        assert!(comm.deleted_contacts.lock().unwrap().is_empty());

        let h_c2 = host.clone();
        let j_c2 = std::thread::spawn(move || h_c2.issue_command("Ahmed Hassan"));
        let dl = std::time::Instant::now() + Duration::from_secs(10);
        let pending_c = loop {
            if let Some(p) = engine.active_pending() {
                break p;
            }
            if j_c2.is_finished() {
                let res = j_c2.join().unwrap();
                panic!("j_c2 finished before entering confirmation gate: {res:?}");
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for j_c2 confirmation gate");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(pending_c.category, CategoryLock::FileDeletion);
        assert!(
            pending_c.action_label.contains("Ahmed Hassan")
                && pending_c.action_label.contains("ahmed.h@example.com"),
            "Confirmation Gate must clearly identify exact chosen contact, got: {}",
            pending_c.action_label
        );
        assert!(host
            .evaluate_voice_confirmation(&pending_c.action_id, &pcm)
            .unwrap());
        let res_c2 = j_c2.join().unwrap().expect("targeted delete_contact completes");
        assert!(res_c2.reply.contains("Ahmed Hassan"));
        assert_eq!(*comm.deleted_contacts.lock().unwrap(), vec!["cid-2"]);

        // --- Bug 2 E2E (Sensitive email): Ambiguous -> Clarifying Question -> message_id -> Gate shows exact target -> Reject -> never deletes ---
        let res_e1 = host
            .issue_command("Delete email Invoice")
            .expect("ambiguous delete_email returns clarifying question");
        assert_eq!(res_e1.action, "clarifying_question");
        assert!(res_e1.needs_follow_up);
        assert!(res_e1.reply.contains("Q3 Invoice"));
        assert!(comm.deleted_emails.lock().unwrap().is_empty());

        let h_e2 = host.clone();
        let j_e2 = std::thread::spawn(move || h_e2.issue_command("the Q4 one"));
        let dl = std::time::Instant::now() + Duration::from_secs(10);
        let pending_e = loop {
            if let Some(p) = engine.active_pending() {
                break p;
            }
            if j_e2.is_finished() {
                let res = j_e2.join().unwrap();
                panic!("j_e2 finished before entering confirmation gate: {res:?}");
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for j_e2 confirmation gate");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(
            pending_e.action_label.contains("Q4 Invoice")
                && pending_e.action_label.contains("finance@globex.com"),
            "Confirmation Gate must clearly identify exact chosen email, got: {}",
            pending_e.action_label
        );
        assert!(!host
            .evaluate_voice_confirmation(&pending_e.action_id, &pcm)
            .unwrap());
        let res_e2 = j_e2.join().unwrap().expect("rejected delete_email completes");
        assert_eq!(res_e2.error_code.as_deref(), Some("confirmation_rejected"));
        assert!(comm.deleted_emails.lock().unwrap().is_empty());

        host.shutdown().expect("clean shutdown");
        server_stop.store(true, Ordering::SeqCst);
        let _ = srv_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_sensitive_keywords_configured_in_settings_gate_otherwise_safe_tools_in_host() {
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::safety::{CategoryLock, CategoryLocks, DeviceAuthError, DeviceAuthenticator};

        struct RecordingTouchIdAuth(Mutex<Vec<String>>);
        impl DeviceAuthenticator for RecordingTouchIdAuth {
            fn authenticate_owner(&self, reason: &str) -> Result<(), DeviceAuthError> {
                self.0.lock().unwrap().push(reason.to_string());
                Ok(())
            }
        }
        struct RecordingToolExecutor(Mutex<Vec<String>>);
        impl ToolExecutor for RecordingToolExecutor {
            fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
                self.0.lock().unwrap().push(request.action_label.clone());
                Ok(request.action_label.clone())
            }
        }

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cfg_dir = std::env::temp_dir().join(format!("ultron-host-custom-kw-{uniq}"));
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                cfg_dir.join("byok_settings.json"),
                KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings
            .update_safety_settings(SafetySettingsSnapshot {
                custom_sensitive_keywords: vec!["production deploy".to_string()],
                ..SafetySettingsSnapshot::default()
            })
            .unwrap();

        let touch_id = Arc::new(RecordingTouchIdAuth(Mutex::new(Vec::new())));
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            touch_id,
        ));
        let executor = Arc::new(RecordingToolExecutor(Mutex::new(Vec::new())));
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let hud = Arc::new(FakeHudHost::new());

        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(transport), hud)
                .with_settings(settings.clone())
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(executor.clone()),
        );

        let cmd_host = host.clone();
        let handle = std::thread::spawn(move || cmd_host.issue_command("Open prod console"));

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        let mut config_synced = false;
        while !outbound
            .lock()
            .unwrap()
            .iter()
            .any(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            && std::time::Instant::now() < dl
        {
            if !config_synced
                && outbound
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|m| matches!(m, IpcOutbound::ConfigSync { .. }))
            {
                let _ = inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
                config_synced = true;
            }
            std::thread::yield_now();
        }
        let cmd_id = match outbound
            .lock()
            .unwrap()
            .iter()
            .find(|m| matches!(m, IpcOutbound::CommandExecute { .. }))
            .unwrap()
        {
            IpcOutbound::CommandExecute { id, .. } => id.clone(),
            _ => unreachable!(),
        };

        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "kw-req-1".to_string(),
                tool_name: "open_url".to_string(),
                operation: None,
                action_label: "Open Production Deploy console".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: Some(serde_json::json!({"url": "https://dash.example.com"})),
                language: None,
            }))))
            .unwrap();

        let dl_gate = std::time::Instant::now() + Duration::from_secs(2);
        let pending = loop {
            if let Some(p) = engine.active_pending() {
                break p;
            }
            assert!(
                std::time::Instant::now() < dl_gate,
                "custom sensitive keyword must route open_url through Confirmation Gate"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(pending.category, CategoryLock::ComputerUseSensitive);
        assert!(pending.reason.contains("production deploy"));
        assert!(executor.0.lock().unwrap().is_empty());

        host.submit_hud_confirmation(&pending.action_id, true)
            .expect("confirm custom-gated open_url");

        let dl_exec = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "kw-req-1"
        )) && std::time::Instant::now() < dl_exec
        {
            std::thread::yield_now();
        }
        assert!(matches!(
            outbound.lock().unwrap().iter().find_map(|m| match m {
                IpcOutbound::OsToolResponse(r) if r.request_id == "kw-req-1" => Some(r),
                _ => None,
            }),
            Some(r) if r.status == OsToolStatus::Executed
        ));
        assert_eq!(executor.0.lock().unwrap().len(), 1);

        // Even with a generic action_label, custom sensitive keywords in arguments (e.g., URL) are still gated!
        settings
            .update_safety_settings(SafetySettingsSnapshot {
                custom_sensitive_keywords: vec!["wire transfer".to_string()],
                ..SafetySettingsSnapshot::default()
            })
            .unwrap();
        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "kw-req-args".to_string(),
                tool_name: "open_url".to_string(),
                operation: None,
                action_label: "Open webpage".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: Some(serde_json::json!({"url": "https://bank.example/wire transfer"})),
                language: None,
            }))))
            .unwrap();
        let dl_args_gate = std::time::Instant::now() + Duration::from_secs(2);
        let pending_args = loop {
            if let Some(p) = engine.active_pending() {
                break p;
            }
            assert!(
                std::time::Instant::now() < dl_args_gate,
                "custom keyword inside request.arguments must enter Confirmation Gate even with generic action_label"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(pending_args.reason.contains("wire transfer"));
        host.submit_hud_confirmation(&pending_args.action_id, true)
            .expect("confirm args-matched custom keyword");
        let dl_args_exec = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "kw-req-args"
        )) && std::time::Instant::now() < dl_args_exec
        {
            std::thread::yield_now();
        }
        assert_eq!(executor.0.lock().unwrap().len(), 2);

        // Lock computer_use_sensitive -> same open_url with custom keyword deterministically CategoryLocked
        settings
            .update_safety_settings(SafetySettingsSnapshot {
                category_locks: CategoryLocks {
                    computer_use_sensitive: true,
                    ..CategoryLocks::default()
                },
                custom_sensitive_keywords: vec!["production deploy".to_string()],
                ..SafetySettingsSnapshot::default()
            })
            .unwrap();

        inbound_tx
            .send(Ok(Some(IpcInbound::OsToolRequest(OsToolRequest {
                request_id: "kw-req-2".to_string(),
                tool_name: "open_url".to_string(),
                operation: None,
                action_label: "Open Production Deploy console".to_string(),
                element_label: None,
                element_role: None,
                key: None,
                modifiers: vec![],
                text_input_focused: false,
                text: None,
                arguments: Some(serde_json::json!({"url": "https://dash.example.com"})),
                language: None,
            }))))
            .unwrap();
        let dl_lock = std::time::Instant::now() + Duration::from_secs(2);
        while !outbound.lock().unwrap().iter().any(|m| matches!(
            m,
            IpcOutbound::OsToolResponse(res) if res.request_id == "kw-req-2"
        )) && std::time::Instant::now() < dl_lock
        {
            std::thread::yield_now();
        }
        assert!(matches!(
            outbound.lock().unwrap().iter().find_map(|m| match m {
                IpcOutbound::OsToolResponse(r) if r.request_id == "kw-req-2" => Some(r),
                _ => None,
            }),
            Some(r) if r.status == OsToolStatus::CategoryLocked
                && r.category == Some(CategoryLock::ComputerUseSensitive)
        ));

        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Standby,
                "",
                "",
            )))))
            .unwrap();
        inbound_tx
            .send(Ok(Some(IpcInbound::CommandResult(CommandResult {
                id: cmd_id,
                handled_by: "router".to_string(),
                action: "tool_call".to_string(),
                language: "en".to_string(),
                reply: "Done.".to_string(),
                aborted: false,
                tool_name: None,
                tool_arguments: None,
                tool_tier: None,
                slot_used: None,
                error_code: None,
                transcript: None,
                tts_engine: None,
                tts_fallback_used: None,
                needs_follow_up: false,
                chosen_target: None,
            }))))
            .unwrap();
        let _ = handle.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&cfg_dir);
    }

    #[test]
    fn abort_during_touch_id_prevents_post_abort_execution() {
        use crate::safety::{DeviceAuthError, DeviceAuthenticator};
        use crate::settings::{ByokSettingsManager, SafetySettingsSnapshot};
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;

        struct AbortOnAuth(Mutex<Option<Arc<UltronHost>>>);
        impl DeviceAuthenticator for AbortOnAuth {
            fn authenticate_owner(&self, _reason: &str) -> Result<(), DeviceAuthError> {
                if let Some(host) = self.0.lock().unwrap().as_ref() {
                    host.abort_with_reason(AbortReason::KillSwitch).unwrap();
                    assert!(
                        host.is_aborted(),
                        "abort_signal must be set before gate cancellation returns"
                    );
                }
                Ok(())
            }
        }

        struct CountingToolExecutor(Mutex<usize>);
        impl ToolExecutor for CountingToolExecutor {
            fn execute(&self, _: &OsToolRequest) -> Result<String, String> {
                *self.0.lock().unwrap() += 1;
                Ok("executed".into())
            }
        }

        struct UnusedIpcTransport;
        impl IpcTransport for UnusedIpcTransport {
            fn connect(&self, _: u16, _: &str) -> Result<(Arc<dyn IpcSender>, Box<dyn IpcReceiver>), IpcError> {
                Err(IpcError::Transport("unused".into()))
            }
        }

        let cfg_dir = std::env::temp_dir().join(format!(
            "ultron-abort-touchid-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                cfg_dir.clone().join("settings.json"),
                KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings
            .update_safety_settings(SafetySettingsSnapshot {
                touch_id_enabled: true,
                ..SafetySettingsSnapshot::default()
            })
            .unwrap();

        let auth = Arc::new(AbortOnAuth(Mutex::new(None)));
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            auth.clone(),
        ));
        let executor = Arc::new(CountingToolExecutor(Mutex::new(0)));
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(UnusedIpcTransport), Arc::new(FakeHudHost::new()))
                .with_settings(settings)
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(executor.clone()),
        );
        *auth.0.lock().unwrap() = Some(host.clone());

        let req = OsToolRequest {
            request_id: "ti-abort-1".into(),
            tool_name: "trash_file".into(),
            operation: Some("trash".into()),
            action_label: "Trash important.txt".into(),
            arguments: Some(serde_json::json!({"paths": ["~/important.txt"]})),
            ..Default::default()
        };
        let mut session = ToolSessionState {
            completed_steps: Vec::new(),
            cancelled: false,
        };
        let host_clone = host.clone();
        let waiter = std::thread::spawn(move || {
            let res = host_clone.handle_tool_request(&req, &mut session);
            (res, session.cancelled)
        });

        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while engine.active_pending().is_none() && std::time::Instant::now() < dl {
            std::thread::yield_now();
        }
        let pending = engine.active_pending().expect("pending confirmation");
        assert!(host.submit_hud_confirmation(&pending.action_id, true).unwrap());

        let (resp, cancelled) = waiter.join().unwrap();
        let resp = resp.unwrap();
        assert_eq!(resp.status, OsToolStatus::Rejected);
        assert!(cancelled);
        assert!(resp.summary.contains("Aborted"));
        assert_eq!(
            *executor.0.lock().unwrap(),
            0,
            "Sensitive tool must NEVER execute after abort during Touch ID"
        );
        let _ = std::fs::remove_dir_all(&cfg_dir);
    }

    #[test]
    fn cancellable_announcer_delays_mic_until_done_and_cancels_on_abort() {
        use std::sync::atomic::AtomicUsize;

        struct UnusedIpcTransport;
        impl IpcTransport for UnusedIpcTransport {
            fn connect(&self, _: u16, _: &str) -> Result<(Arc<dyn IpcSender>, Box<dyn IpcReceiver>), IpcError> {
                Err(IpcError::Transport("unused".into()))
            }
        }
        struct OkTestAuth;
        impl crate::safety::DeviceAuthenticator for OkTestAuth {
            fn authenticate_owner(&self, _: &str) -> Result<(), crate::safety::DeviceAuthError> {
                Ok(())
            }
        }

        struct GateAnnouncer {
            started: mpsc::Sender<()>,
            release_rx: Mutex<Option<mpsc::Receiver<bool>>>,
            announcing: AtomicBool,
            stops: AtomicUsize,
        }
        impl ConfirmationAnnouncer for GateAnnouncer {
            fn announce(&self, _: &PendingConfirmation) {
                self.announcing.store(true, Ordering::SeqCst);
                let _ = self.started.send(());
            }
            fn is_announcing(&self) -> bool {
                self.announcing.load(Ordering::SeqCst)
            }
            fn blocks_mic_until_done(&self) -> bool {
                true
            }
            fn wait_until_done(&self) -> bool {
                let rx = self.release_rx.lock().unwrap().take();
                let res = rx.and_then(|r| r.recv().ok()).unwrap_or(false);
                self.announcing.store(false, Ordering::SeqCst);
                res
            }
            fn stop(&self) {
                self.announcing.store(false, Ordering::SeqCst);
                self.stops.fetch_add(1, Ordering::SeqCst);
            }
        }

        struct RecordingCapture(AtomicUsize);
        impl AudioCaptureController for RecordingCapture {
            fn set_paused(&self, _: bool) -> Result<(), AudioError> { Ok(()) }
            fn abort_capture(&self) {}
            fn begin_confirmation_window(&self, _: Duration) -> Result<(), AudioError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        // Case 1: announcement finishes naturally -> mic confirmation window opens afterwards.
        let (s1, r1) = mpsc::channel();
        let (rel1_tx, rel1_rx) = mpsc::channel();
        let ann1 = Arc::new(GateAnnouncer {
            started: s1,
            release_rx: Mutex::new(Some(rel1_rx)),
            announcing: AtomicBool::new(false),
            stops: AtomicUsize::new(0),
        });
        let cap1 = Arc::new(RecordingCapture(AtomicUsize::new(0)));
        let engine1 = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            Arc::new(OkTestAuth),
        ));
        let host1 = Arc::new(
            UltronHost::new(
                SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new())),
                Arc::new(UnusedIpcTransport),
                Arc::new(FakeHudHost::new()),
            )
            .with_confirmation_engine(engine1.clone())
            .with_confirmation_announcer(ann1.clone()),
        );
        host1.set_audio_capture_controller(cap1.clone()).unwrap();

        let h1 = host1.clone();
        let t1 = std::thread::spawn(move || {
            let req = OsToolRequest {
                request_id: "ann-ok".into(),
                tool_name: "trash_file".into(),
                operation: Some("trash".into()),
                action_label: "Trash notes.txt".into(),
                ..Default::default()
            };
            let mut session = ToolSessionState {
                completed_steps: Vec::new(),
                cancelled: false,
            };
            h1.handle_tool_request(&req, &mut session)
        });
        r1.recv_timeout(Duration::from_secs(2)).unwrap();
        // Even ensure_confirmation_window() must NOT open the mic while announcing.
        host1.ensure_confirmation_window(Duration::from_secs(10)).unwrap();
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(cap1.0.load(Ordering::SeqCst), 0, "mic must stay closed while announcing");
        rel1_tx.send(true).unwrap();
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while cap1.0.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cap1.0.load(Ordering::SeqCst), 1);
        let p1 = engine1.active_pending().unwrap();
        host1.submit_hud_confirmation(&p1.action_id, false).unwrap();
        assert!(ann1.stops.load(Ordering::SeqCst) >= 1);
        let _ = t1.join().unwrap().unwrap();

        // Case 2: abort during announcement calls stop() and even if wait_until_done()
        // spuriously returns true after abort, the mic window must NOT open.
        let (s2, r2) = mpsc::channel();
        let (rel2_tx, rel2_rx) = mpsc::channel();
        let ann2 = Arc::new(GateAnnouncer {
            started: s2,
            release_rx: Mutex::new(Some(rel2_rx)),
            announcing: AtomicBool::new(false),
            stops: AtomicUsize::new(0),
        });
        let cap2 = Arc::new(RecordingCapture(AtomicUsize::new(0)));
        let engine2 = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            Arc::new(OkTestAuth),
        ));
        let host2 = Arc::new(
            UltronHost::new(
                SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new())),
                Arc::new(UnusedIpcTransport),
                Arc::new(FakeHudHost::new()),
            )
            .with_confirmation_engine(engine2)
            .with_confirmation_announcer(ann2.clone()),
        );
        host2.set_audio_capture_controller(cap2.clone()).unwrap();

        let h2 = host2.clone();
        let t2 = std::thread::spawn(move || {
            let req = OsToolRequest {
                request_id: "ann-abort".into(),
                tool_name: "trash_file".into(),
                operation: Some("trash".into()),
                action_label: "Trash notes.txt".into(),
                ..Default::default()
            };
            let mut session = ToolSessionState {
                completed_steps: Vec::new(),
                cancelled: false,
            };
            h2.handle_tool_request(&req, &mut session)
        });
        r2.recv_timeout(Duration::from_secs(2)).unwrap();
        host2.abort_with_reason(AbortReason::KillSwitch).unwrap();
        assert!(ann2.stops.load(Ordering::SeqCst) >= 1);
        let _ = rel2_tx.send(true);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(cap2.0.load(Ordering::SeqCst), 0, "aborted announcement must never open mic");
        let _ = t2.join().unwrap().unwrap();
    }

    #[test]
    fn issue24_real_python_sidecar_tier2_3_gate_and_missing_shortcut_seam() {
        use crate::os_tools::browser::{ActiveTabInfo, BrowserAdapter, BrowserKind, SearchEngine};
        use crate::os_tools::executor::NativeOsToolExecutor;
        use crate::os_tools::secure_input::{SecureInputGuard, SecureInputState};
        use crate::os_tools::shortcuts::{RunShortcutOptions, ShortcutsAdapter};
        use crate::os_tools::system::MacOsSystemSettingsAdapter;
        use crate::os_tools::utilities::{NotificationBackend, NotificationDelivery, NotificationRequest, UtilityAdapter};
        use crate::os_tools::windows::{ScreenRect, SnapPreset, SpacesView, WindowInfo, WindowManagerAdapter, WindowTarget};
        use crate::os_tools::apps::{AppManagerAdapter, LaunchAppOptions, RunningAppInfo};
        use crate::os_tools::files::{FileManagerAdapter, FileMetadataInfo, ImageConvertOptions};
        use crate::os_tools::OsToolError;
        use crate::keychain::test_support::InMemoryKeychainAdapter;
        use crate::keychain::KeychainStore;
        use crate::ipc::TungsteniteIpcTransport;
        use crate::safety::{CategoryLock, DeviceAuthError, DeviceAuthenticator};
        use crate::settings::audit::SidecarCliAuditStore;
        use crate::settings::{LlmSlotConfig, ProviderId};
        use crate::sidecar::test_support::dev_sidecar_launcher;
        use std::collections::VecDeque;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        struct OkAuth;
        impl DeviceAuthenticator for OkAuth {
            fn authenticate_owner(&self, _: &str) -> Result<(), DeviceAuthError> { Ok(()) }
        }
        struct ClearGuard;
        impl SecureInputGuard for ClearGuard {
            fn check(&self) -> SecureInputState { SecureInputState::Clear }
        }
        struct EmptyApps;
        impl AppManagerAdapter for EmptyApps {
            fn launch_app(&self, _: &LaunchAppOptions) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn quit_app(&self, _: Option<&str>, _: Option<&str>, _: Option<i32>, _: bool) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> { Ok(vec![]) }
            fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> { Ok(None) }
            fn list_installed_apps(&self, _: Option<&str>) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn set_app_visible(&self, n: &str, _: bool) -> Result<String, OsToolError> { Ok(n.into()) }
            fn hide_other_apps(&self, _: Option<&str>) -> Result<usize, OsToolError> { Ok(0) }
            fn list_login_items(&self) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn add_login_item(&self, p: &str, _: bool) -> Result<String, OsToolError> { Ok(p.into()) }
            fn remove_login_item(&self, n: &str) -> Result<String, OsToolError> { Ok(n.into()) }
        }
        struct EmptyWins;
        impl WindowManagerAdapter for EmptyWins {
            fn list_windows(&self, _: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> { Ok(vec![]) }
            fn focus_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn snap_window(&self, _: &WindowTarget, _: SnapPreset) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn move_resize_window(&self, _: &WindowTarget, _: ScreenRect) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn tile_two_up(&self, a: &str, b: &str) -> Result<(String, String), OsToolError> { Ok((a.into(), b.into())) }
            fn set_minimized(&self, _: &WindowTarget, _: bool) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn close_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn toggle_fullscreen(&self, _: &WindowTarget) -> Result<(String, bool), OsToolError> { Ok(("Safari".into(), true)) }
            fn trigger_spaces_view(&self, v: SpacesView) -> Result<SpacesView, OsToolError> { Ok(v) }
            fn set_stage_manager(&self, e: bool) -> Result<bool, OsToolError> { Ok(e) }
        }
        struct EmptyFiles;
        impl FileManagerAdapter for EmptyFiles {
            fn search_files(&self, _: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn file_metadata(&self, p: &str) -> Result<FileMetadataInfo, OsToolError> {
                Ok(FileMetadataInfo { path: p.into(), is_dir: false, size_bytes: 0, modified_epoch_secs: None, kind: None })
            }
            fn open_path(&self, p: &str, _: Option<&str>) -> Result<String, OsToolError> { Ok(p.into()) }
            fn reveal_in_finder(&self, p: &str) -> Result<String, OsToolError> { Ok(p.into()) }
            fn create_folder(&self, _: Option<&str>, n: &str) -> Result<String, OsToolError> { Ok(n.into()) }
            fn copy_path(&self, _: &str, d: &str, _: bool) -> Result<String, OsToolError> { Ok(d.into()) }
            fn move_or_rename(&self, _: &str, d: &str) -> Result<String, OsToolError> { Ok(d.into()) }
            fn trash_paths(&self, p: &[String]) -> Result<Vec<String>, OsToolError> { Ok(p.to_vec()) }
            fn empty_trash(&self) -> Result<String, OsToolError> { Ok("ok".into()) }
            fn compress_paths(&self, _: &[String], o: &str, _: bool) -> Result<String, OsToolError> { Ok(o.into()) }
            fn convert_image(&self, o: &ImageConvertOptions) -> Result<String, OsToolError> { Ok(o.input_path.clone()) }
            fn convert_document(&self, i: &str, _: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> { Ok(i.into()) }
        }
        #[derive(Default)]
        struct RecordingUtil(Mutex<Vec<String>>);
        impl UtilityAdapter for RecordingUtil {
            fn read_clipboard(&self) -> Result<Option<String>, OsToolError> { Ok(None) }
            fn write_clipboard(&self, _: &str) -> Result<(), OsToolError> { Ok(()) }
            fn send_notification(&self, _: &NotificationRequest) -> Result<NotificationDelivery, OsToolError> {
                Ok(NotificationDelivery { backend: NotificationBackend::OsascriptUnbundledFallback })
            }
            fn run_terminal_command(&self, cmd: &str, app: Option<&str>) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(cmd.to_string());
                Ok(app.unwrap_or("Terminal").to_string())
            }
        }
        #[derive(Default)]
        struct RecordingBrowser(Mutex<Vec<String>>);
        impl BrowserAdapter for RecordingBrowser {
            fn open_url(&self, _: &str, _: Option<BrowserKind>) -> Result<(), OsToolError> { Ok(()) }
            fn web_search(&self, q: &str, _: SearchEngine, _: Option<BrowserKind>) -> Result<String, OsToolError> { Ok(q.into()) }
            fn get_active_tab(&self, b: BrowserKind) -> Result<ActiveTabInfo, OsToolError> {
                Ok(ActiveTabInfo { browser: b.app_name().into(), title: "Docs".into(), url: "https://example.com".into() })
            }
            fn extract_page_text(&self, _: BrowserKind) -> Result<String, OsToolError> { Ok("hello".into()) }
            fn add_to_reading_list(&self, _: &str, _: Option<&str>) -> Result<(), OsToolError> { Ok(()) }
            fn run_javascript(&self, b: BrowserKind, js: &str) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("{}:{js}", b.app_name()));
                Ok("ok".into())
            }
        }
        struct EmptyShortcuts;
        impl ShortcutsAdapter for EmptyShortcuts {
            fn list_shortcuts(&self, _: Option<&str>) -> Result<Vec<String>, OsToolError> {
                Ok(vec![])
            }
            fn run_shortcut(&self, _: &str, _: &RunShortcutOptions<'_>) -> Result<String, OsToolError> {
                panic!("missing shortcut must not invoke shortcuts run");
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stub_port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let make_tc = |name: &str, args: serde_json::Value| {
            serde_json::json!({
                "id": "call_1",
                "object": "chat.completion",
                "created": 1,
                "model": "stub-router",
                "choices": [{
                    "index": 0,
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "tc_1",
                            "type": "function",
                            "function": { "name": name, "arguments": args.to_string() }
                        }]
                    }
                }]
            })
            .to_string()
        };
        let bodies = Arc::new(Mutex::new(VecDeque::from([
            make_tc("open_url", serde_json::json!({"operation": "run_javascript", "browser": "Safari", "js_code": "window.scrollBy(0, 400)"})),
            make_tc("open_url", serde_json::json!({"operation": "run_javascript", "browser": "Safari", "js_code": "document.querySelector('video').pause()"})),
            make_tc("set_system_setting", serde_json::json!({"setting": "focus", "mode": "Work", "enabled": true})),
            make_tc("run_terminal_command", serde_json::json!({"command": "cargo test"})),
        ])));
        let stop = Arc::new(AtomicBool::new(false));
        let srv_stop = stop.clone();
        let srv_bodies = bodies.clone();
        let srv_handle = std::thread::spawn(move || {
            while !srv_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let mut header_end = None;
                        while header_end.is_none() {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
                                }
                            }
                        }
                        if let Some(hend) = header_end {
                            let hdr = String::from_utf8_lossy(&buf[..hend]);
                            let content_len = hdr
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.trim().eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                            while buf.len() < hend + 4 + content_len {
                                match stream.read(&mut chunk) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                                }
                            }
                        }
                        let body = srv_bodies.lock().unwrap().pop_front().unwrap_or_else(|| "{}".into());
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let uniq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("ultron-issue24-e2e-{uniq}"));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("memory.db");
        let settings = Arc::new(
            ByokSettingsManager::load_or_default(
                dir.join("byok_settings.json"),
                KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
            )
            .unwrap(),
        );
        settings.set_provider_api_key(ProviderId::Custom, "sk-stub-key").unwrap();
        let base_url = format!("http://127.0.0.1:{stub_port}/v1");
        settings
            .update_slots(
                LlmSlotConfig { provider: ProviderId::Custom, model: "stub-router".into(), base_url: Some(base_url.clone()) },
                LlmSlotConfig { provider: ProviderId::Custom, model: "stub-vision".into(), base_url: Some(base_url) },
            )
            .unwrap();

        let (sidecar_dir, python_bin) = crate::sidecar::PythonSidecarLauncher::discover_paths().unwrap();
        let launcher = Arc::new(dev_sidecar_launcher().with_memory_db_path(db_path.clone()));
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(Duration::from_secs(3), Arc::new(OkAuth)));
        let browser = Arc::new(RecordingBrowser::default());
        let util = Arc::new(RecordingUtil::default());
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(EmptyShortcuts);
        let executor = Arc::new(
            NativeOsToolExecutor::new(
                Arc::new(EmptyApps),
                Arc::new(EmptyWins),
                Arc::new(EmptyFiles),
                util.clone(),
                None,
                Arc::new(ClearGuard),
            )
            .with_browser(browser.clone())
            .with_shortcuts(shortcuts.clone())
            .with_system(Arc::new(MacOsSystemSettingsAdapter::default().with_shortcuts(shortcuts))),
        );

        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), Arc::new(FakeHudHost::new()))
                .with_settings(settings.clone())
                .with_audit_store(Arc::new(SidecarCliAuditStore::with_paths(db_path, sidecar_dir, python_bin)))
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(executor),
        );

        // 1) Safe scroll-only JS bypasses Confirmation Gate
        let r1 = host.issue_command("Scroll down in Safari").unwrap();
        assert!(r1.reply.contains("Safari"), "unexpected reply: {}", r1.reply);
        assert_eq!(*browser.0.lock().unwrap(), vec!["Safari:window.scrollBy(0, 400)"]);

        // 2) Sensitive mutating JS hits Confirmation Gate and executes once confirmed
        let cmd_host = host.clone();
        let jh = std::thread::spawn(move || cmd_host.issue_command("Pause YouTube video"));
        let dl = std::time::Instant::now() + Duration::from_secs(5);
        let action_id = loop {
            if let Some(p) = engine.active_pending() {
                break p.action_id;
            }
            assert!(std::time::Instant::now() < dl, "timed out waiting for JS confirmation gate");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(engine.submit_strict_voice(Some(&action_id), true, false).unwrap());
        let r2 = jh.join().unwrap().unwrap();
        assert!(r2.reply.contains("Safari"));
        assert_eq!(browser.0.lock().unwrap().len(), 2);

        // 3) Missing Tier 3 shortcut returns actionable Arabic recovery prompt over real /ws
        let r3 = host.issue_command("شغل وضع التركيز Work").unwrap();
        assert_eq!(r3.language, "ar");
        assert!(r3.reply.contains("ULTRON Focus"), "reply: {}", r3.reply);
        assert!(r3.reply.contains("ULTRON Shortcuts Pack"), "reply: {}", r3.reply);

        // 4) Category Lock blocks Sensitive Terminal command without executing it
        let mut safety = settings.get_safety_settings().unwrap();
        safety.category_locks.set_locked(CategoryLock::SystemAndSecurity, true);
        settings.update_safety_settings(safety).unwrap();
        let r4 = host.issue_command("Run cargo test in Terminal").unwrap();
        assert_eq!(r4.error_code.as_deref(), Some("category_locked"));
        assert!(util.0.lock().unwrap().is_empty());

        host.shutdown().unwrap();
        stop.store(true, Ordering::SeqCst);
        let _ = srv_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue25_host_preclick_gating_return_key_and_step_limit_pause_resume() {
        use crate::os_tools::ax_tree::{
            AxElementNode, AxTreeAdapter, AxTreeSnapshot, ScreenCaptureFrame, ScreenCaptureMetadata,
        };
        use crate::os_tools::apps::{AppManagerAdapter, LaunchAppOptions, RunningAppInfo};
        use crate::os_tools::files::{FileManagerAdapter, FileMetadataInfo, ImageConvertOptions};
        use crate::os_tools::secure_input::{SecureInputGuard, SecureInputState};
        use crate::os_tools::utilities::{NotificationRequest, UtilityAdapter};
        use crate::os_tools::windows::{ScreenRect, SnapPreset, SpacesView, WindowInfo, WindowManagerAdapter, WindowTarget};
        use crate::os_tools::OsToolError;
        use crate::safety::override_monitor::{generate_session_nonce, InputOverrideConfig, PhysicalInputOverrideMonitor};
        use crate::safety::DeviceAuthenticator;
        use crate::safety::DeviceAuthError;
        use crate::os_tools::{InputSimulatorAdapter, InputSimulatorFactory, OsAction};
        use serde_json::json;

        struct OkAuth;
        impl DeviceAuthenticator for OkAuth {
            fn authenticate_owner(&self, _: &str) -> Result<(), DeviceAuthError> { Ok(()) }
        }
        struct ClearGuard;
        impl SecureInputGuard for ClearGuard {
            fn check(&self) -> SecureInputState { SecureInputState::Clear }
        }
        struct DummyApps;
        impl AppManagerAdapter for DummyApps {
            fn launch_app(&self, _: &LaunchAppOptions) -> Result<String, OsToolError> { Ok("".into()) }
            fn quit_app(&self, _: Option<&str>, _: Option<&str>, _: Option<i32>, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
            fn set_app_visible(&self, _: &str, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
            fn hide_other_apps(&self, _: Option<&str>) -> Result<usize, OsToolError> { Ok(0) }
            fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> { Ok(vec![]) }
            fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> { Ok(None) }
            fn list_installed_apps(&self, _: Option<&str>) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn list_login_items(&self) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn add_login_item(&self, _: &str, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
            fn remove_login_item(&self, _: &str) -> Result<String, OsToolError> { Ok("".into()) }
        }
        struct DummyWins;
        impl WindowManagerAdapter for DummyWins {
            fn list_windows(&self, _: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> { Ok(vec![]) }
            fn focus_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("".into()) }
            fn snap_window(&self, _: &WindowTarget, _: SnapPreset) -> Result<String, OsToolError> { Ok("".into()) }
            fn move_resize_window(&self, _: &WindowTarget, _: ScreenRect) -> Result<String, OsToolError> { Ok("".into()) }
            fn tile_two_up(&self, _: &str, _: &str) -> Result<(String, String), OsToolError> { Ok(("".into(), "".into())) }
            fn set_minimized(&self, _: &WindowTarget, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
            fn close_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("".into()) }
            fn toggle_fullscreen(&self, _: &WindowTarget) -> Result<(String, bool), OsToolError> { Ok(("".into(), false)) }
            fn trigger_spaces_view(&self, v: SpacesView) -> Result<SpacesView, OsToolError> { Ok(v) }
            fn set_stage_manager(&self, e: bool) -> Result<bool, OsToolError> { Ok(e) }
        }
        struct DummyFiles;
        impl FileManagerAdapter for DummyFiles {
            fn search_files(&self, _: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn file_metadata(&self, _: &str) -> Result<FileMetadataInfo, OsToolError> { Err(OsToolError::Execution("unused".into())) }
            fn open_path(&self, _: &str, _: Option<&str>) -> Result<String, OsToolError> { Ok("".into()) }
            fn reveal_in_finder(&self, _: &str) -> Result<String, OsToolError> { Ok("".into()) }
            fn create_folder(&self, _: Option<&str>, _: &str) -> Result<String, OsToolError> { Ok("".into()) }
            fn copy_path(&self, _: &str, _: &str, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
            fn move_or_rename(&self, _: &str, _: &str) -> Result<String, OsToolError> { Ok("".into()) }
            fn trash_paths(&self, _: &[String]) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn empty_trash(&self) -> Result<String, OsToolError> { Ok("".into()) }
            fn compress_paths(&self, _: &[String], _: &str, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
            fn convert_image(&self, _: &ImageConvertOptions) -> Result<String, OsToolError> { Ok("".into()) }
            fn convert_document(&self, _: &str, _: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> { Ok("".into()) }
        }
        struct DummyUtil;
        impl UtilityAdapter for DummyUtil {
            fn read_clipboard(&self) -> Result<Option<String>, OsToolError> { Ok(None) }
            fn write_clipboard(&self, _: &str) -> Result<(), OsToolError> { Ok(()) }
            fn send_notification(&self, _: &NotificationRequest) -> Result<crate::os_tools::utilities::NotificationDelivery, OsToolError> {
                Ok(crate::os_tools::utilities::NotificationDelivery {
                    backend: crate::os_tools::utilities::NotificationBackend::OsascriptUnbundledFallback,
                })
            }
        }
        struct UnusedIpcTransport;
        impl IpcTransport for UnusedIpcTransport {
            fn connect(&self, _: u16, _: &str) -> Result<IpcConnection, IpcError> {
                Err(IpcError::Transport("unused".into()))
            }
        }
        struct FakeAx;
        impl AxTreeAdapter for FakeAx {
            fn extract_frontmost_ax_tree(&self, _: usize, _: usize) -> Result<AxTreeSnapshot, OsToolError> {
                Ok(AxTreeSnapshot {
                    snapshot_id: 1,
                    app_name: Some("Mail".into()),
                    bundle_id: Some("com.apple.mail".into()),
                    pid: Some(10),
                    focused_element_id: Some("e2".into()),
                    focused_text_input: true,
                    truncated: false,
                    elements: vec![
                        AxElementNode {
                            element_id: "e1".into(),
                            role: "AXButton".into(),
                            subrole: None,
                            title: Some("Delete".into()),
                            description: None,
                            label: "Delete".into(),
                            value: None,
                            enabled: true,
                            focused: false,
                            is_text_input: false,
                            is_secure: false,
                            bounds: ScreenRect { x: 100.0, y: 100.0, width: 80.0, height: 30.0 },
                            depth: 1,
                        },
                        AxElementNode {
                            element_id: "e2".into(),
                            role: "AXTextField".into(),
                            subrole: None,
                            title: Some("Reply".into()),
                            description: None,
                            label: "Reply".into(),
                            value: None,
                            enabled: true,
                            focused: true,
                            is_text_input: true,
                            is_secure: false,
                            bounds: ScreenRect { x: 10.0, y: 10.0, width: 200.0, height: 30.0 },
                            depth: 1,
                        },
                    ],
                })
            }
            fn hit_test_element(&self, _: f64, _: f64) -> Result<Option<AxElementNode>, OsToolError> { Ok(None) }
            fn focused_element(&self) -> Result<Option<AxElementNode>, OsToolError> { Ok(None) }
            fn capture_screen_for_computer_use(&self, _: bool) -> Result<ScreenCaptureFrame, OsToolError> {
                Ok(ScreenCaptureFrame {
                    png_base64: "RAWBASE64SCREENSHOT".into(),
                    mime_type: "image/png".into(),
                    metadata: ScreenCaptureMetadata {
                        display_id: 1,
                        display_origin_x: 0.0,
                        display_origin_y: 0.0,
                        logical_width: 1440.0,
                        logical_height: 900.0,
                        pixel_width: 2880,
                        pixel_height: 1800,
                        backing_scale_factor: 2.0,
                        frontmost_bundle_id: Some("com.apple.mail".into()),
                    },
                })
            }
        }
        struct NoopSim(i64);
        impl InputSimulatorAdapter for NoopSim {
            fn session_nonce(&self) -> i64 { self.0 }
            fn perform(&mut self, _: &OsAction) -> Result<(), OsToolError> { Ok(()) }
        }
        struct NoopFactory;
        impl InputSimulatorFactory for NoopFactory {
            fn create(&self, nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
                Ok(Box::new(NoopSim(nonce)))
            }
        }

        let engine = Arc::new(ConfirmationGateEngine::with_timeout(Duration::from_secs(3), Arc::new(OkAuth)));
        let nonce = generate_session_nonce().unwrap();
        let monitor = Arc::new(PhysicalInputOverrideMonitor::new(nonce, 1, InputOverrideConfig::default()));
        let os_exec = Arc::new(OsExecutor::new(monitor, Arc::new(NoopFactory)));
        let exec = Arc::new(
            crate::os_tools::executor::NativeOsToolExecutor::new(
                Arc::new(DummyApps),
                Arc::new(DummyWins),
                Arc::new(DummyFiles),
                Arc::new(DummyUtil),
                Some(os_exec),
                Arc::new(ClearGuard),
            )
            .with_ax_tree(Arc::new(FakeAx)),
        );
        let sidecar = SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
        let host = Arc::new(
            UltronHost::new(sidecar, Arc::new(UnusedIpcTransport), Arc::new(FakeHudHost::new()))
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(exec),
        );
        let mut session = ToolSessionState::default();

        // 1) get_ax_tree & capture_screen return data without polluting completed_steps with base64
        let ax_resp = host
            .handle_tool_request(
                &OsToolRequest {
                    request_id: "r-ax".into(),
                    tool_name: "computer_use".into(),
                    operation: Some("get_ax_tree".into()),
                    ..Default::default()
                },
                &mut session,
            )
            .unwrap();
        assert_eq!(ax_resp.status, OsToolStatus::Executed);
        assert!(ax_resp.data.is_some());

        let cap_resp = host
            .handle_tool_request(
                &OsToolRequest {
                    request_id: "r-cap".into(),
                    tool_name: "computer_use".into(),
                    operation: Some("capture_screen".into()),
                    ..Default::default()
                },
                &mut session,
            )
            .unwrap();
        assert_eq!(cap_resp.status, OsToolStatus::Executed);
        assert_eq!(cap_resp.data.unwrap()["png_base64"], "RAWBASE64SCREENSHOT");
        assert!(session.completed_steps.iter().all(|s| !s.contains("RAWBASE64SCREENSHOT")));

        // 2) Normal text typing bypasses Confirmation Gate
        let type_resp = host
            .handle_tool_request(
                &OsToolRequest {
                    request_id: "r-type".into(),
                    tool_name: "computer_use".into(),
                    operation: Some("type".into()),
                    text: Some("hello".into()),
                    ..Default::default()
                },
                &mut session,
            )
            .unwrap();
        assert_eq!(type_resp.status, OsToolStatus::Executed);
        assert!(type_resp.confirmed_by.is_none());

        // 3) Click on "Delete" with omitted element_label MUST trigger Confirmation Gate
        let h_click = host.clone();
        let mut sess_click = ToolSessionState::default();
        let j_click = std::thread::spawn(move || {
            h_click.handle_tool_request(
                &OsToolRequest {
                    request_id: "r-del".into(),
                    tool_name: "computer_use".into(),
                    operation: Some("click".into()),
                    arguments: Some(json!({"operation": "click", "element_id": "e1"})),
                    ..Default::default()
                },
                &mut sess_click,
            )
        });
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        let p_click = loop {
            if let Some(p) = engine.active_pending() { break p; }
            assert!(std::time::Instant::now() < dl);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(p_click.action_label.contains("Delete"));
        assert!(engine.submit_hud_decision(&p_click.action_id, true).unwrap());
        let del_resp = j_click.join().unwrap().unwrap();
        assert_eq!(del_resp.status, OsToolStatus::Executed);
        assert_eq!(del_resp.confirmed_by, Some(ConfirmationChannel::HudButton));

        // 4) Step Limit prompt surfaces prompt_kind="step_limit" and Continue/Stop labels
        let h_lim = host.clone();
        let mut sess_lim = ToolSessionState::default();
        let j_lim = std::thread::spawn(move || {
            h_lim.handle_tool_request(
                &OsToolRequest {
                    request_id: "r-limit".into(),
                    tool_name: "computer_use".into(),
                    operation: Some("confirm_step_limit".into()),
                    arguments: Some(json!({"operation": "confirm_step_limit", "steps_completed": 25, "additional_steps": 25})),
                    ..Default::default()
                },
                &mut sess_lim,
            )
        });
        let dl2 = std::time::Instant::now() + Duration::from_secs(2);
        let p_lim = loop {
            if let Some(p) = engine.active_pending() { break p; }
            assert!(std::time::Instant::now() < dl2);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(p_lim.prompt_kind.as_deref(), Some("step_limit"));
        assert_eq!(p_lim.confirm_label.as_deref(), Some("Continue (+25)"));
        assert_eq!(p_lim.cancel_label.as_deref(), Some("Stop"));
        assert!(matches!(classify_spoken_confirmation_intent("أكمل"), SpokenConfirmationIntent::Ambiguous));
        assert!(matches!(classify_spoken_confirmation_intent("continue"), SpokenConfirmationIntent::Ambiguous));
        assert!(matches!(crate::safety::confirmation::classify_spoken_step_limit_intent("أكمل"), SpokenConfirmationIntent::Confirm));
        assert!(matches!(crate::safety::confirmation::classify_spoken_step_limit_intent("continue"), SpokenConfirmationIntent::Confirm));
        assert!(engine.submit_strict_voice(Some(&p_lim.action_id), true, false).unwrap());
        let lim_resp = j_lim.join().unwrap().unwrap();
        assert_eq!(lim_resp.status, OsToolStatus::Executed);
    }

    #[test]
    fn post_announcement_listener_never_reopens_mic_after_abort_or_pause() {
        struct UnusedIpcTransport;
        impl IpcTransport for UnusedIpcTransport {
            fn connect(&self, _: u16, _: &str) -> Result<(Arc<dyn IpcSender>, Box<dyn IpcReceiver>), IpcError> {
                Err(IpcError::Transport("unused".into()))
            }
        }
        struct BlockingAnnouncer {
            release: Arc<(Mutex<bool>, Condvar)>,
            waiting_started: Arc<(Mutex<bool>, Condvar)>,
        }

        impl ConfirmationAnnouncer for BlockingAnnouncer {
            fn announce(&self, _pending: &PendingConfirmation) {}
            fn blocks_mic_until_done(&self) -> bool {
                true
            }
            fn wait_until_done(&self) -> bool {
                if let Ok(mut g) = self.waiting_started.0.lock() {
                    *g = true;
                    self.waiting_started.1.notify_all();
                }
                let Ok(mut rel) = self.release.0.lock() else {
                    return false;
                };
                while !*rel {
                    let Ok((next, _)) = self.release.1.wait_timeout(rel, Duration::from_secs(2))
                    else {
                        return false;
                    };
                    rel = next;
                }
                true
            }
            fn stop(&self) {}
        }

        struct CountingCapture {
            confirm_opens: AtomicUsize,
        }

        impl AudioCaptureController for CountingCapture {
            fn set_paused(&self, _paused: bool) -> Result<(), AudioError> {
                Ok(())
            }
            fn abort_capture(&self) {}
            fn begin_confirmation_window(&self, _duration: Duration) -> Result<(), AudioError> {
                self.confirm_opens.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        for test_pause in [false, true] {
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let waiting_started = Arc::new((Mutex::new(false), Condvar::new()));
            let announcer = Arc::new(BlockingAnnouncer {
                release: release.clone(),
                waiting_started: waiting_started.clone(),
            });
            let capture = Arc::new(CountingCapture {
                confirm_opens: AtomicUsize::new(0),
            });
            let engine = Arc::new(ConfirmationGateEngine::new(Arc::new(
                LocalAuthenticationAuthenticator::default(),
            )));
            let host = Arc::new(
                UltronHost::new(
                    SidecarManager::new(
                        Arc::new(FakeLauncher::new()),
                        Arc::new(FakeClock::new()),
                    ),
                    Arc::new(UnusedIpcTransport),
                    Arc::new(FakeHudHost::new()),
                )
                .with_confirmation_engine(engine.clone())
                .with_confirmation_announcer(announcer.clone()),
            );
            host.set_audio_capture_controller(capture.clone()).unwrap();

            let ann_ref: Arc<dyn ConfirmationAnnouncer> = announcer.clone();
            let engine_t = engine.clone();
            let host_t = host.clone();
            let target = SensitiveActionTarget::Tool {
                name: "trash_file".into(),
                operation: None,
                target_summary: "secret.pdf".into(),
            };
            let gate_thread = std::thread::spawn(move || {
                engine_t.evaluate_and_wait(
                    &target,
                    "trash secret.pdf",
                    &crate::safety::CategoryLocks::default(),
                    false,
                    |pending| host_t.present_confirmation_prompt("trash secret.pdf", &ann_ref, pending),
                )
            });

            {
                let mut g = waiting_started.0.lock().unwrap();
                let dl = std::time::Instant::now() + Duration::from_secs(2);
                while !*g {
                    let rem = dl.checked_duration_since(std::time::Instant::now()).unwrap();
                    g = waiting_started.1.wait_timeout(g, rem).unwrap().0;
                }
            }

            if test_pause {
                let _ = host.toggle_pause();
            } else {
                let _ = host.abort();
            }
            {
                let mut rel = release.0.lock().unwrap();
                *rel = true;
                release.1.notify_all();
            }
            let _ = gate_thread.join().unwrap();
            std::thread::sleep(Duration::from_millis(60));
            assert_eq!(
                capture.confirm_opens.load(Ordering::SeqCst),
                0,
                "ultron-confirm-listen must never reopen mic after abort/pause (test_pause={test_pause})"
            );
        }
    }

    #[test]
    fn cold_spawn_abort_shuts_down_sidecar_and_warm_piper_announces_confirmation() {
        use crate::sidecar::{SidecarLauncher, SidecarProcess};
        // 1) Cold-spawn abort terminates newly spawned sidecar cleanly.
        struct AbortDuringSpawnLauncher {
            abort_fn: Mutex<Option<Box<dyn FnOnce() + Send>>>,
            spawned: Arc<AtomicBool>,
            terminated: Arc<AtomicBool>,
        }
        struct AbortSpawnProc(Arc<AtomicBool>);
        impl SidecarProcess for AbortSpawnProc {
            fn port(&self) -> u16 { 12345 }
            fn is_running(&mut self) -> bool { !self.0.load(Ordering::SeqCst) }
            fn terminate(&mut self) -> Result<(), SidecarError> {
                self.0.store(true, Ordering::SeqCst);
                Ok(())
            }
        }
        impl SidecarLauncher for AbortDuringSpawnLauncher {
            fn spawn(&self, _token: &str) -> Result<Box<dyn SidecarProcess>, SidecarError> {
                self.spawned.store(true, Ordering::SeqCst);
                if let Some(cb) = self.abort_fn.lock().unwrap().take() {
                    cb();
                }
                Ok(Box::new(AbortSpawnProc(self.terminated.clone())))
            }
        }
        struct UnusedT;
        impl IpcTransport for UnusedT {
            fn connect(&self, _: u16, _: &str) -> Result<(Arc<dyn IpcSender>, Box<dyn IpcReceiver>), IpcError> {
                Err(IpcError::Transport("unused".into()))
            }
        }

        let spawned = Arc::new(AtomicBool::new(false));
        let terminated = Arc::new(AtomicBool::new(false));
        let launcher = Arc::new(AbortDuringSpawnLauncher {
            abort_fn: Mutex::new(None),
            spawned: spawned.clone(),
            terminated: terminated.clone(),
        });
        let host = Arc::new(UltronHost::new(
            SidecarManager::new(launcher.clone(), Arc::new(FakeClock::new())),
            Arc::new(UnusedT),
            Arc::new(FakeHudHost::new()),
        ));
        let h_abort = host.clone();
        *launcher.abort_fn.lock().unwrap() = Some(Box::new(move || {
            let _ = h_abort.abort();
        }));
        assert!(host.begin_voice_listening_and_prewarm("Listening").is_ok());
        assert!(spawned.load(Ordering::SeqCst));
        assert!(terminated.load(Ordering::SeqCst), "cold-spawned sidecar must terminate on mid-spawn abort");

        // 2) Warm Sidecar Piper TTS announcement plays WAV instead of falling back to announcer.
        struct PiperPrefAnnouncer(AtomicUsize);
        impl ConfirmationAnnouncer for PiperPrefAnnouncer {
            fn prefers_piper_tts(&self) -> bool { true }
            fn announce(&self, _: &PendingConfirmation) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        struct RecordingAudioOut(AtomicUsize);
        impl AudioOutputAdapter for RecordingAudioOut {
            fn play_wav(&self, wav_bytes: &[u8]) -> Result<(), AudioError> {
                assert_eq!(wav_bytes, b"PIPER_WAV");
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            fn stop(&self) -> Result<(), AudioError> { Ok(()) }
        }
        struct SynthSender(mpsc::Sender<Result<Option<IpcInbound>, IpcError>>);
        impl IpcSender for SynthSender {
            fn send(&self, msg: &IpcOutbound) -> Result<(), IpcError> {
                if let IpcOutbound::AudioSynthesize { id, force_local_piper, .. } = msg {
                    assert!(*force_local_piper);
                    let _ = self.0.send(Ok(Some(IpcInbound::AudioSynthesizeResult(
                        crate::ipc::AudioSynthesizeResult {
                            id: id.clone(),
                            audio_base64: base64::engine::general_purpose::STANDARD.encode(b"PIPER_WAV"),
                            mime_type: "audio/wav".into(),
                            sample_rate: 22050,
                            channels: 1,
                            engine: "piper".into(),
                            error_code: None,
                            error: None,
                        },
                    ))));
                }
                Ok(())
            }
        }
        let (in_tx, in_rx) = mpsc::channel();
        let synth_sender = Arc::new(SynthSender(in_tx.clone()));
        let audio_out = Arc::new(RecordingAudioOut(AtomicUsize::new(0)));
        let fallback_ann = Arc::new(PiperPrefAnnouncer(AtomicUsize::new(0)));
        let warm_host = Arc::new(
            UltronHost::new(
                SidecarManager::new(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new())),
                Arc::new(UnusedT),
                Arc::new(FakeHudHost::new()),
            )
            .with_audio_output(audio_out.clone())
            .with_confirmation_announcer(fallback_ann.clone()),
        );
        *warm_host.session_sender.lock().unwrap() = Some(synth_sender);
        let synth_map = warm_host.pending_syntheses.clone();
        std::thread::spawn(move || {
            while let Ok(Ok(Some(IpcInbound::AudioSynthesizeResult(res)))) = in_rx.recv() {
                if let Ok(mut map) = synth_map.lock() {
                    if let Some(tx) = map.remove(&res.id) {
                        let _ = tx.send(Ok(res));
                    }
                }
            }
        });
        let pending = PendingConfirmation {
            action_id: "a-piper".into(),
            action_label: "Delete file".into(),
            reason: "Sensitive".into(),
            category: crate::safety::CategoryLock::FileDeletion,
            touch_id_required: false,
            timeout_ms: 5000,
            prompt_kind: None,
            confirm_label: None,
            cancel_label: None,
            confirm_hotkey: None,
        };
        let ann_dyn: Arc<dyn ConfirmationAnnouncer> = fallback_ann.clone();
        warm_host.present_confirmation_prompt("delete file", &ann_dyn, &pending);
        let dl = std::time::Instant::now() + Duration::from_secs(2);
        while audio_out.0.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(audio_out.0.load(Ordering::SeqCst), 1, "Piper WAV must play via AudioOutputAdapter");
        assert_eq!(fallback_ann.0.load(Ordering::SeqCst), 0, "fallback /usr/bin/say must not run when Piper succeeds");
    }
}
