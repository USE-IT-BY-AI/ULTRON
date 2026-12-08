use crate::audio::capture::{AudioInputAdapter, CpalAudioInputAdapter};
use crate::audio::ort_support::StandbyModelPaths;
use crate::audio::standby::{
    CommandTrigger, StandbyAudioConfig, StandbyAudioEvent, StandbyAudioMachine, StandbyAudioRuntime,
};
use crate::audio::vad::{NoopVadDetector, SileroVadV5, VadDetector};
use crate::audio::wakeword::{NoopWakeWordDetector, OpenWakeWordDetector, WakeWordDetector};
use crate::audio::{AudioError, PostVadAudioBuffer};
use crate::host::{NoopAudioCaptureController, UltronHost};
#[cfg(target_os = "macos")]
use crate::safety::iohid::MacOsIoHidAdapter;
use crate::safety::ptt::{
    HidInputAdapter, PushToTalkEvent, PushToTalkHotkey, PushToTalkMonitor, SafetyError,
};
use std::fmt;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceError {
    Audio(AudioError),
    Safety(SafetyError),
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Audio(err) => write!(f, "{err}"),
            Self::Safety(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for VoiceError {}

impl From<AudioError> for VoiceError {
    fn from(err: AudioError) -> Self {
        Self::Audio(err)
    }
}

impl From<SafetyError> for VoiceError {
    fn from(err: SafetyError) -> Self {
        Self::Safety(err)
    }
}

pub struct VoicePipelineOptions {
    pub vad: Box<dyn VadDetector>,
    pub wake_word: Box<dyn WakeWordDetector>,
    pub audio_config: StandbyAudioConfig,
    pub ptt_hotkey: PushToTalkHotkey,
    pub start_paused: bool,
}

enum VoiceDispatchJob {
    BeginListeningAndPrewarm(CommandTrigger),
    IssueAudioCommand(PostVadAudioBuffer),
    CancelListening,
    Shutdown,
}

fn listening_detail(trigger: CommandTrigger) -> &'static str {
    match trigger {
        CommandTrigger::WakeWord => "Listening...",
        CommandTrigger::PushToTalk => "Push-to-Talk...",
    }
}

fn enqueue_capture_start(
    host: &UltronHost,
    tx: &mpsc::Sender<VoiceDispatchJob>,
    trigger: CommandTrigger,
) {
    let _ = host.interrupt_if_command_active();
    let _ = tx.send(VoiceDispatchJob::BeginListeningAndPrewarm(trigger));
}

pub struct VoicePipeline {
    host: Arc<UltronHost>,
    audio_runtime: Arc<StandbyAudioRuntime>,
    _ptt_monitor: Option<PushToTalkMonitor>,
    job_tx: Option<mpsc::Sender<VoiceDispatchJob>>,
    dispatch_worker: Option<JoinHandle<()>>,
}

impl VoicePipeline {
    pub fn start(
        host: Arc<UltronHost>,
        audio_adapter: Arc<dyn AudioInputAdapter>,
        hid_adapter: Option<&dyn HidInputAdapter>,
        options: VoicePipelineOptions,
    ) -> Result<Self, VoiceError> {
        let (job_tx, job_rx) = mpsc::channel::<VoiceDispatchJob>();
        let dispatch_host = host.clone();
        let dispatch_worker = thread::Builder::new()
            .name("ultron-voice-dispatch".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    match job {
                        VoiceDispatchJob::BeginListeningAndPrewarm(trigger) => {
                            let _ = dispatch_host
                                .begin_voice_listening_and_prewarm(listening_detail(trigger));
                        }
                        VoiceDispatchJob::IssueAudioCommand(buffer) => {
                            let _ = dispatch_host.issue_audio_command(buffer);
                        }
                        VoiceDispatchJob::CancelListening => {
                            let _ = dispatch_host.cancel_voice_listening();
                        }
                        VoiceDispatchJob::Shutdown => break,
                    }
                }
            })
            .map_err(|e| AudioError::Capture(format!("failed to spawn voice dispatch thread: {e}")))?;

        let mut machine =
            StandbyAudioMachine::new(options.audio_config, options.vad, options.wake_word);
        if options.start_paused {
            let _ = machine.set_paused(true);
        }

        let event_host = host.clone();
        let event_tx = job_tx.clone();
        let audio_runtime = Arc::new(StandbyAudioRuntime::start(
            audio_adapter,
            machine,
            move |event| match event {
                StandbyAudioEvent::WakeWordDetected { .. } => {
                    enqueue_capture_start(&event_host, &event_tx, CommandTrigger::WakeWord);
                }
                StandbyAudioEvent::PushToTalkStarted => {
                    enqueue_capture_start(&event_host, &event_tx, CommandTrigger::PushToTalk);
                }
                StandbyAudioEvent::CommandCaptured { buffer, .. } => {
                    let _ = event_tx.send(VoiceDispatchJob::IssueAudioCommand(buffer));
                }
                StandbyAudioEvent::CaptureDiscarded { .. } => {
                    let _ = event_tx.send(VoiceDispatchJob::CancelListening);
                }
            },
        )?);

        let _ = host.set_audio_capture_controller(audio_runtime.clone());
        if options.start_paused {
            let _ = host.set_initial_paused(true);
        }

        let ptt_monitor = match hid_adapter {
            Some(adapter) => {
                let ptt_runtime = audio_runtime.clone();
                match PushToTalkMonitor::start(adapter, options.ptt_hotkey, move |ptt_event| {
                    match ptt_event {
                        PushToTalkEvent::Pressed => {
                            let _ = ptt_runtime.begin_push_to_talk();
                        }
                        PushToTalkEvent::Released => {
                            let _ = ptt_runtime.end_push_to_talk();
                        }
                    }
                }) {
                    Ok(monitor) => Some(monitor),
                    Err(SafetyError::InputMonitoringDenied) => {
                        eprintln!(
                            "ULTRON Input Monitoring permission not yet granted; starting Standby audio without hardware Push-to-Talk."
                        );
                        None
                    }
                    Err(err) => return Err(VoiceError::Safety(err)),
                }
            }
            None => None,
        };

        Ok(Self {
            host,
            audio_runtime,
            _ptt_monitor: ptt_monitor,
            job_tx: Some(job_tx),
            dispatch_worker: Some(dispatch_worker),
        })
    }

    pub fn start_system(
        host: Arc<UltronHost>,
        resource_dir: Option<&Path>,
    ) -> Result<Self, VoiceError> {
        let (vad, wake_word, models_present): (
            Box<dyn VadDetector>,
            Box<dyn WakeWordDetector>,
            bool,
        ) = if let Some(paths) = StandbyModelPaths::discover(resource_dir) {
            let vad = SileroVadV5::from_file(&paths.silero_vad)?;
            let wake = OpenWakeWordDetector::from_files(
                &paths.speech_embedding,
                &paths.wakeword_classifier,
            )?;
            (Box::new(vad), Box::new(wake), true)
        } else {
            eprintln!(
                "ULTRON standby ONNX models not found in assets/models; starting in Paused (Push-to-Talk-only) mode so the microphone stays released until Wake Word models are installed."
            );
            (Box::new(NoopVadDetector), Box::new(NoopWakeWordDetector), false)
        };

        // Start in Standby when Wake Word models are installed (Voiceprint CAM++ enforcement
        // lands in #18); otherwise stay Paused (Push-to-Talk-only) with the mic released.
        let start_paused = !models_present;

        let audio_adapter = Arc::new(CpalAudioInputAdapter);
        #[cfg(target_os = "macos")]
        let hid = MacOsIoHidAdapter;

        #[cfg(target_os = "macos")]
        let hid_opt: Option<&dyn HidInputAdapter> = Some(&hid);
        #[cfg(not(target_os = "macos"))]
        let hid_opt: Option<&dyn HidInputAdapter> = None;

        Self::start(
            host,
            audio_adapter,
            hid_opt,
            VoicePipelineOptions {
                vad,
                wake_word,
                audio_config: StandbyAudioConfig {
                    wake_word_available: models_present,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                start_paused,
            },
        )
    }
}

impl Drop for VoicePipeline {
    fn drop(&mut self) {
        self._ptt_monitor = None;
        let _ = self
            .host
            .set_audio_capture_controller(Arc::new(NoopAudioCaptureController));
        let _ = self.audio_runtime.set_paused(true);
        if let Some(tx) = self.job_tx.take() {
            let _ = tx.send(VoiceDispatchJob::Shutdown);
        }
        if let Some(handle) = self.dispatch_worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::{FakeAudioInputAdapter, RecordingAudioOutputAdapter};
    use crate::audio::vad::VadDetector;
    use crate::audio::wakeword::WakeWordDetector;
    use crate::host::HudWindowHost;
    use crate::ipc::{
        AudioEncoding, AudioReplyPayload, CommandResult, IpcConnection, IpcError, IpcInbound,
        IpcOutbound, IpcReceiver, IpcSender, IpcTransport, UiStateUpdate, UltronState,
    };
    use crate::safety::ptt::{
        HidEventCallback, HidEventSource, HidKeyEvent, HidKeyUsage, HidListenerHandle,
        HID_PAGE_KEYBOARD_OR_KEYPAD, HID_USAGE_KEYBOARD_RIGHT_ALT,
    };
    use crate::sidecar::test_support::{FakeClock, FakeLauncher};
    use crate::sidecar::SidecarManager;
    use base64::Engine as _;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::time::{Duration, Instant};

    struct TestHudHost {
        active: AtomicBool,
        updates: Mutex<Vec<UltronState>>,
    }

    impl TestHudHost {
        fn new() -> Self {
            Self {
                active: AtomicBool::new(false),
                updates: Mutex::new(Vec::new()),
            }
        }

        fn states(&self) -> Vec<UltronState> {
            self.updates.lock().unwrap().clone()
        }
    }

    impl HudWindowHost for TestHudHost {
        fn ensure_hud_created(&self) -> Result<(), String> {
            self.active.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String> {
            self.updates.lock().unwrap().push(update.state);
            Ok(())
        }

        fn destroy_hud(&self) -> Result<(), String> {
            self.active.store(false, Ordering::SeqCst);
            Ok(())
        }

        fn is_hud_active(&self) -> bool {
            self.active.load(Ordering::SeqCst)
        }
    }

    struct TestHidHandle;
    impl HidListenerHandle for TestHidHandle {}

    struct TestHidAdapter {
        cb: Mutex<Option<HidEventCallback>>,
    }

    impl TestHidAdapter {
        fn new() -> Self {
            Self {
                cb: Mutex::new(None),
            }
        }

        fn emit(&self, ev: HidKeyEvent) {
            if let Some(cb) = self.cb.lock().unwrap().as_ref() {
                cb(ev);
            }
        }
    }

    impl HidInputAdapter for TestHidAdapter {
        fn start_keyboard_listener(
            &self,
            on_event: HidEventCallback,
        ) -> Result<Box<dyn HidListenerHandle>, SafetyError> {
            *self.cb.lock().unwrap() = Some(on_event);
            Ok(Box::new(TestHidHandle))
        }
    }

    struct EnergyVad;
    impl VadDetector for EnergyVad {
        fn speech_probability(&mut self, samples_512: &[f32]) -> Result<f32, AudioError> {
            let peak = samples_512.iter().copied().fold(0.0f32, |a, b| a.max(b.abs()));
            Ok(if peak >= 0.2 { 0.95 } else { 0.05 })
        }

        fn reset(&mut self) {}
    }

    struct ThresholdWakeWord {
        trigger_after_calls: usize,
        calls: usize,
    }

    impl WakeWordDetector for ThresholdWakeWord {
        fn process_chunk_1280(&mut self, _samples_1280: &[f32]) -> Result<f32, AudioError> {
            self.calls += 1;
            if self.calls >= self.trigger_after_calls {
                Ok(0.95)
            } else {
                Ok(0.05)
            }
        }

        fn reset(&mut self) {}
    }

    struct AutoSender {
        outbound: Arc<Mutex<Vec<IpcOutbound>>>,
        inbound_tx: mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
    }

    impl IpcSender for AutoSender {
        fn send(&self, message: &IpcOutbound) -> Result<(), IpcError> {
            self.outbound.lock().unwrap().push(message.clone());
            match message {
                IpcOutbound::ConfigSync { .. } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
                }
                IpcOutbound::SecurityAbort { id, .. } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Standby, "", "Aborted"),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                        CommandResult {
                            id: id.clone(),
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
                        },
                    ))));
                }
                IpcOutbound::AudioCommandStream { id, .. } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Thinking, "Who created you?", ""),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Acting, "Who created you?", "Done."),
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
                            text: "Done.".to_string(),
                        },
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                        CommandResult {
                            id: id.clone(),
                            handled_by: "fast_path".to_string(),
                            action: "creator_attribution".to_string(),
                            language: "en".to_string(),
                            reply: "Done.".to_string(),
                            aborted: false,
                            tool_name: None,
                            tool_arguments: None,
                            tool_tier: None,
                            slot_used: None,
                            error_code: None,
                            transcript: Some("Who created you?".to_string()),
                            tts_engine: Some("piper".to_string()),
                            tts_fallback_used: Some(false),
                        },
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Standby, "", ""),
                    ))));
                }
                IpcOutbound::CommandExecute { .. } => {}
            }
            Ok(())
        }
    }

    struct AutoReceiver {
        rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
    }

    impl IpcReceiver for AutoReceiver {
        fn recv(&mut self) -> Result<Option<IpcInbound>, IpcError> {
            match self.rx.recv() {
                Ok(v) => v,
                Err(_) => Ok(None),
            }
        }
    }

    struct AutoTransport {
        outbound: Arc<Mutex<Vec<IpcOutbound>>>,
    }

    impl AutoTransport {
        fn new() -> Self {
            Self {
                outbound: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn outbound_messages(&self) -> Vec<IpcOutbound> {
            self.outbound.lock().unwrap().clone()
        }
    }

    impl IpcTransport for AutoTransport {
        fn connect(&self, _port: u16, _token: &str) -> Result<IpcConnection, IpcError> {
            let (tx, rx) = mpsc::channel();
            Ok((
                Arc::new(AutoSender {
                    outbound: self.outbound.clone(),
                    inbound_tx: tx,
                }),
                Box::new(AutoReceiver { rx }),
            ))
        }
    }

    fn right_alt_key() -> HidKeyUsage {
        HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
        }
    }

    #[test]
    fn wake_word_spawns_sidecar_in_parallel_then_delivers_completed_command_to_stt() {
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher.clone(), Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport.clone(), hud.clone()));

        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());
        let hid_adapter = TestHidAdapter::new();

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            Some(&hid_adapter),
            VoicePipelineOptions {
                vad: Box::new(EnergyVad),
                wake_word: Box::new(ThresholdWakeWord {
                    trigger_after_calls: 2,
                    calls: 0,
                }),
                audio_config: StandbyAudioConfig {
                    pre_roll_samples: 2_560,
                    command_onset_padding_samples: 512,
                    vad_hangover_frames: 2,
                    end_of_speech_silence_frames: 3,
                    min_command_samples: 512,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                start_paused: false,
            },
        )
        .expect("start voice pipeline");

        assert_eq!(audio_adapter.active_streams(), 1);
        assert_eq!(launcher.spawn_count(), 0);

        // Wake word speech triggers parallel lazy sidecar spawn BEFORE end-of-speech!
        audio_adapter.push_samples(&vec![0.5f32; 2_560]);

        let deadline = Instant::now() + Duration::from_secs(2);
        while launcher.spawn_count() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(launcher.spawn_count(), 1, "sidecar must spawn on Wake Word");
        assert!(hud.is_hud_active(), "HUD must open immediately on Wake Word");

        // No AudioCommandStream sent yet while command is still being spoken
        assert!(transport.outbound_messages().is_empty());

        // Spoken command + end-of-speech silence delivers completed post-VAD buffer to STT
        audio_adapter.push_samples(&vec![0.4f32; 2_048]);
        audio_adapter.push_samples(&vec![0.0f32; 2_048]);

        let deadline = Instant::now() + Duration::from_secs(2);
        while transport.outbound_messages().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }

        let sent = transport.outbound_messages();
        assert!(matches!(
            sent.first(),
            Some(IpcOutbound::AudioCommandStream {
                encoding: AudioEncoding::PcmS16le,
                sample_rate: 16_000,
                channels: 1,
                ..
            })
        ));
        assert_eq!(launcher.spawn_count(), 1, "must reuse parallel-spawned sidecar");

        let deadline = Instant::now() + Duration::from_secs(2);
        while hud.is_hud_active() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);
    }

    #[test]
    fn paused_mode_releases_mic_and_allows_physical_push_to_talk_while_rejecting_synthetic() {
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher.clone(), Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport.clone(), hud.clone()));

        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());
        let hid_adapter = TestHidAdapter::new();

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            Some(&hid_adapter),
            VoicePipelineOptions {
                vad: Box::new(EnergyVad),
                wake_word: Box::new(ThresholdWakeWord {
                    trigger_after_calls: 99,
                    calls: 0,
                }),
                audio_config: StandbyAudioConfig {
                    min_command_samples: 512,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                start_paused: false,
            },
        )
        .expect("start voice pipeline");

        assert_eq!(audio_adapter.active_streams(), 1);

        // Toggle Paused -> tears down mic completely & updates state to Paused
        let state = host.toggle_pause().expect("toggle pause");
        assert_eq!(state, UltronState::Paused);
        assert_eq!(audio_adapter.active_streams(), 0);
        assert!(hud.states().contains(&UltronState::Paused));

        // Synthetic CGEvent/enigo key press is ignored
        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: true,
            source: HidEventSource::SyntheticCgEvent,
        });
        assert_eq!(audio_adapter.active_streams(), 0);
        assert_eq!(launcher.spawn_count(), 0);

        // Physical Push-to-Talk while Paused captures and submits Command, then re-releases mic
        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert_eq!(audio_adapter.active_streams(), 1);

        audio_adapter.push_samples(&vec![0.35f32; 1_024]);
        std::thread::sleep(Duration::from_millis(40));

        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });
        assert_eq!(audio_adapter.active_streams(), 0);

        let deadline = Instant::now() + Duration::from_secs(2);
        while transport.outbound_messages().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            transport.outbound_messages().first(),
            Some(IpcOutbound::AudioCommandStream {
                voiceprint_score,
                ..
            }) if (*voiceprint_score - 1.0).abs() < 1e-6
        ));

        let deadline = Instant::now() + Duration::from_secs(2);
        while hud.is_hud_active() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert_eq!(audio_adapter.active_streams(), 0);
    }

    #[test]
    fn start_paused_keeps_microphone_released_until_physical_push_to_talk() {
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport.clone(), hud.clone()));

        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());
        let hid_adapter = TestHidAdapter::new();

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            Some(&hid_adapter),
            VoicePipelineOptions {
                vad: Box::new(NoopVadDetector),
                wake_word: Box::new(NoopWakeWordDetector),
                audio_config: StandbyAudioConfig {
                    min_command_samples: 512,
                    wake_word_available: false,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                start_paused: true,
            },
        )
        .expect("start paused PTT-only pipeline");

        assert_eq!(audio_adapter.active_streams(), 0);
        assert_eq!(host.current_state().state, UltronState::Paused);

        // Resuming without Wake Word models must keep mic closed
        assert!(host.toggle_pause().is_err());
        assert_eq!(audio_adapter.active_streams(), 0);
        assert_eq!(host.current_state().state, UltronState::Paused);

        // Physical Push-to-Talk works immediately even when started paused
        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert_eq!(audio_adapter.active_streams(), 1);
        audio_adapter.push_samples(&vec![0.35f32; 1_024]);
        std::thread::sleep(Duration::from_millis(40));
        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });
        assert_eq!(audio_adapter.active_streams(), 0);

        let deadline = Instant::now() + Duration::from_secs(2);
        while transport.outbound_messages().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            transport.outbound_messages().first(),
            Some(IpcOutbound::AudioCommandStream { .. })
        ));
    }

    #[test]
    fn ptt_barge_in_stops_active_playback_before_starting_next_voice_capture() {
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let audio_out = Arc::new(RecordingAudioOutputAdapter::blocking_until_stopped());
        let host = Arc::new(
            UltronHost::new(sidecar, transport.clone(), hud.clone())
                .with_audio_output(audio_out.clone()),
        );

        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());
        let hid_adapter = TestHidAdapter::new();

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            Some(&hid_adapter),
            VoicePipelineOptions {
                vad: Box::new(EnergyVad),
                wake_word: Box::new(ThresholdWakeWord {
                    trigger_after_calls: 99,
                    calls: 0,
                }),
                audio_config: StandbyAudioConfig {
                    min_command_samples: 512,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                start_paused: false,
            },
        )
        .expect("start voice pipeline");

        // Start first command that blocks inside audio playback
        let first_host = host.clone();
        let first_buf = PostVadAudioBuffer::from_i16_mono_16khz(&[100, -100], 1.0).unwrap();
        let first_handle = std::thread::spawn(move || first_host.issue_audio_command(first_buf));
        audio_out.wait_until_playing();

        // Physical PTT barge-in mid-playback must stop active playback cleanly and start new capture
        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while audio_out.stop_count() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(audio_out.stop_count() >= 1);
        assert!(first_handle.join().unwrap().is_ok());

        // HUD enters Listening cleanly after barge-in, then second command completes
        let deadline = Instant::now() + Duration::from_secs(2);
        while !hud.is_hud_active() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(hud.is_hud_active());

        audio_adapter.push_samples(&vec![0.4f32; 1_024]);
        std::thread::sleep(Duration::from_millis(40));
        hid_adapter.emit(HidKeyEvent {
            key: right_alt_key(),
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while transport
            .outbound_messages()
            .iter()
            .filter(|m| matches!(m, IpcOutbound::AudioCommandStream { .. }))
            .count()
            < 2
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let audio_streams = transport
            .outbound_messages()
            .iter()
            .filter(|m| matches!(m, IpcOutbound::AudioCommandStream { .. }))
            .count();
        assert_eq!(audio_streams, 2);
    }
}
