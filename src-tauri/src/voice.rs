use crate::audio::capture::{AudioInputAdapter, CpalAudioInputAdapter, MonoResampler16k};
use crate::audio::ort_support::{discover_voiceprint_model, StandbyModelPaths};
use crate::audio::preroll::f32_to_i16_pcm;
use crate::audio::standby::{
    CommandTrigger, StandbyAudioConfig, StandbyAudioEvent, StandbyAudioMachine, StandbyAudioRuntime,
};
use crate::audio::vad::{NoopVadDetector, SileroVadV5, VadDetector};
use crate::audio::voiceprint::{
    FileVoiceprintModelFactory, LazyVoiceprintVerifier, VerificationTier, VoiceprintGate,
    VoiceprintProfileStore, VoiceprintStatus, DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
    ENROLLMENT_PHRASE_COUNT,
};
use crate::audio::wakeword::{NoopWakeWordDetector, OpenWakeWordDetector, WakeWordDetector};
use crate::audio::{AudioError, PostVadAudioBuffer};
use crate::host::{NoopAudioCaptureController, UltronHost};
use crate::settings::audit::{AuditAppendRequest, AuditOutcomeKind, VoiceprintAuditStatus};
#[cfg(target_os = "macos")]
use crate::safety::iohid::MacOsIoHidAdapter;
use crate::safety::kill_switch::KillSwitchMonitor;
use crate::safety::ptt::{
    ConfirmHotkey, HidInputAdapter, PushToTalkEvent, PushToTalkHotkey, PushToTalkMonitor,
    SafetyError,
};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::HeapRb;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceprintUiSnapshot {
    pub status: VoiceprintStatus,
    pub enrolled_at_epoch_ms: Option<u64>,
    pub phrases_required: usize,
    pub phrases_recorded: usize,
    pub standard_threshold: f32,
    pub strict_threshold: f32,
    pub model_available: bool,
    pub wake_word_models_available: bool,
}

pub struct VoicePipelineOptions {
    pub vad: Box<dyn VadDetector>,
    pub wake_word: Box<dyn WakeWordDetector>,
    pub audio_config: StandbyAudioConfig,
    pub ptt_hotkey: PushToTalkHotkey,
    pub kill_switch: Option<KillSwitchMonitor>,
    pub voiceprint: Arc<VoiceprintGate>,
    pub wake_word_models_available: bool,
    pub auth_notice_duration: std::time::Duration,
    pub start_paused: bool,
}

enum VoiceDispatchJob {
    BeginListeningAndPrewarm(CommandTrigger),
    HandleCapturedCommand {
        buffer: PostVadAudioBuffer,
        trigger: CommandTrigger,
    },
    CancelListening,
    Shutdown,
}

enum VoiceConfirmJob {
    Evaluate {
        action_id: String,
        buffer: PostVadAudioBuffer,
    },
    EnsureWindow(Duration),
    Shutdown,
}

fn listening_detail(trigger: CommandTrigger) -> &'static str {
    match trigger {
        CommandTrigger::WakeWord => "Listening...",
        CommandTrigger::PushToTalk => "Push-to-Talk...",
        CommandTrigger::FollowUp => "Follow-up listening...",
    }
}

fn process_confirmation_audio(
    host: &UltronHost,
    action_id: &str,
    buffer: &PostVadAudioBuffer,
) {
    if let Ok(pcm) = buffer.to_i16_samples() {
        let _ = host.evaluate_voice_confirmation(action_id, &pcm);
    }
    if let Some((_, remaining)) = host.confirmation_engine().active_pending_with_remaining() {
        let _ = host.ensure_confirmation_window(remaining);
    }
}

fn enqueue_capture_start(
    host: &UltronHost,
    tx: &mpsc::Sender<VoiceDispatchJob>,
    trigger: CommandTrigger,
) {
    if host.confirmation_engine().active_pending().is_some() {
        return;
    }
    let _ = host.interrupt_if_command_active();
    let _ = tx.send(VoiceDispatchJob::BeginListeningAndPrewarm(trigger));
}

fn capture_phrase_samples_16k(
    adapter: &dyn AudioInputAdapter,
    target_speech_samples: usize,
    min_speech_samples: usize,
    timeout: Duration,
) -> Result<Vec<i16>, VoiceError> {
    const ENROLL_RING_CAP: usize = 48_000 * 6;
    const PRE_SPEECH_PAD_SAMPLES: usize = 3_200; // 200 ms onset buffer
    const EOS_SILENCE_SAMPLES: usize = 9_600; // 600 ms trailing silence stops capture cleanly
    const SPEECH_PEAK_THRESHOLD: f32 = 0.02;
    const MIN_SPEECH_RMS: f32 = 0.01;

    let rb = HeapRb::<f32>::new(ENROLL_RING_CAP);
    let (mut producer, mut consumer) = rb.split();
    let (format, stream) = adapter.open_input_stream(Box::new(move |samples| {
        let _ = producer.push_slice(samples);
    }))?;
    let mut resampler = MonoResampler16k::new(format.sample_rate, format.channels)?;

    let mut pre_roll = Vec::with_capacity(PRE_SPEECH_PAD_SAMPLES);
    let mut collected = Vec::with_capacity(PRE_SPEECH_PAD_SAMPLES + target_speech_samples);
    let mut speech_started = false;
    let mut active_speech_samples = 0usize;
    let mut trailing_silence_samples = 0usize;
    let mut scratch = vec![0.0f32; 4096];
    let deadline = Instant::now() + timeout;

    while Instant::now() < deadline {
        let popped = consumer.pop_slice(&mut scratch);
        if popped > 0 {
            let mono_16k = resampler.push_interleaved(&scratch[..popped])?;
            for &sample in &mono_16k {
                let voiced = sample.abs() >= SPEECH_PEAK_THRESHOLD;
                if !speech_started {
                    if pre_roll.len() >= PRE_SPEECH_PAD_SAMPLES {
                        pre_roll.remove(0);
                    }
                    pre_roll.push(sample);
                    if voiced {
                        speech_started = true;
                        collected.append(&mut pre_roll);
                        active_speech_samples = 1;
                    }
                } else {
                    collected.push(sample);
                    active_speech_samples += 1;
                    if voiced {
                        trailing_silence_samples = 0;
                    } else {
                        trailing_silence_samples += 1;
                    }
                }
            }
            if speech_started
                && (active_speech_samples >= target_speech_samples
                    || (active_speech_samples >= min_speech_samples
                        && trailing_silence_samples >= EOS_SILENCE_SAMPLES))
            {
                break;
            }
        } else {
            thread::sleep(Duration::from_millis(8));
        }
    }

    drop(stream);

    if !speech_started || active_speech_samples < min_speech_samples {
        return Err(VoiceError::Audio(AudioError::InvalidPcm(
            "Phrase too short; please speak for at least 0.5 seconds.".to_string(),
        )));
    }

    let mean_sq: f64 = collected
        .iter()
        .map(|&s| f64::from(s) * f64::from(s))
        .sum::<f64>()
        / (collected.len() as f64);
    if (mean_sq.sqrt() as f32) < MIN_SPEECH_RMS {
        return Err(VoiceError::Audio(AudioError::InvalidPcm(
            "No voice detected in phrase; please speak closer to your microphone.".to_string(),
        )));
    }

    Ok(f32_to_i16_pcm(&collected))
}

struct EnrollmentPauseGuard<'a> {
    runtime: &'a StandbyAudioRuntime,
    restore_on_drop: bool,
}

impl Drop for EnrollmentPauseGuard<'_> {
    fn drop(&mut self) {
        if self.restore_on_drop {
            let _ = self.runtime.set_paused(false);
        }
    }
}

pub struct VoicePipeline {
    host: Arc<UltronHost>,
    audio_adapter: Arc<dyn AudioInputAdapter>,
    audio_runtime: Arc<StandbyAudioRuntime>,
    voiceprint: Arc<VoiceprintGate>,
    wake_word_models_available: bool,
    enrollment_lock: Mutex<()>,
    enrollment_draft: Mutex<Vec<Vec<f32>>>,
    ptt_monitor: Mutex<Option<PushToTalkMonitor>>,
    job_tx: Mutex<Option<mpsc::Sender<VoiceDispatchJob>>>,
    dispatch_worker: Mutex<Option<JoinHandle<()>>>,
    confirm_tx: Mutex<Option<mpsc::Sender<VoiceConfirmJob>>>,
    confirm_worker: Mutex<Option<JoinHandle<()>>>,
}

impl VoicePipeline {
    pub fn start(
        host: Arc<UltronHost>,
        audio_adapter: Arc<dyn AudioInputAdapter>,
        hid_adapter: Option<&dyn HidInputAdapter>,
        options: VoicePipelineOptions,
    ) -> Result<Self, VoiceError> {
        let voiceprint = options.voiceprint;
        let wake_word_models_available = options.wake_word_models_available;

        let _ = host.set_voiceprint_gate(Some(voiceprint.clone()));

        let (confirm_tx, confirm_rx) = mpsc::channel::<VoiceConfirmJob>();
        let confirm_host = host.clone();
        let confirm_worker = thread::Builder::new()
            .name("ultron-voice-confirm".to_string())
            .spawn(move || {
                while let Ok(job) = confirm_rx.recv() {
                    match job {
                        VoiceConfirmJob::Evaluate {
                            action_id,
                            buffer,
                        } => {
                            process_confirmation_audio(&confirm_host, &action_id, &buffer);
                        }
                        VoiceConfirmJob::EnsureWindow(remaining) => {
                            let _ = confirm_host.ensure_confirmation_window(remaining);
                        }
                        VoiceConfirmJob::Shutdown => break,
                    }
                }
            })
            .map_err(|e| AudioError::Capture(format!("failed to spawn voice confirm thread: {e}")))?;

        let (job_tx, job_rx) = mpsc::channel::<VoiceDispatchJob>();
        let dispatch_host = host.clone();
        let dispatch_voiceprint = voiceprint.clone();
        let notice_duration = options.auth_notice_duration;
        let dispatch_worker = thread::Builder::new()
            .name("ultron-voice-dispatch".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    match job {
                        VoiceDispatchJob::BeginListeningAndPrewarm(trigger) => {
                            let _ = dispatch_host
                                .begin_voice_listening_and_prewarm(listening_detail(trigger));
                        }
                        VoiceDispatchJob::HandleCapturedCommand { mut buffer, trigger } => {
                            if let Some(pending) = dispatch_host.confirmation_engine().active_pending()
                            {
                                process_confirmation_audio(
                                    &dispatch_host,
                                    &pending.action_id,
                                    &buffer,
                                );
                                continue;
                            }
                            match trigger {
                                CommandTrigger::PushToTalk => {
                                    buffer.voiceprint_score = 1.0;
                                    dispatch_voiceprint.reset_failures();
                                    let _ = dispatch_host.issue_audio_command_with_context(
                                        buffer,
                                        Some(VoiceprintAuditStatus::PttBypass),
                                        Some(false),
                                    );
                                }
                                CommandTrigger::WakeWord | CommandTrigger::FollowUp => {
                                    let is_follow_up =
                                        matches!(trigger, CommandTrigger::FollowUp);
                                    let outcome = buffer.to_i16_samples().and_then(|pcm| {
                                        dispatch_voiceprint
                                            .verify_command(&pcm, VerificationTier::Standard)
                                    });
                                    match outcome {
                                        Ok(verdict) if verdict.passed => {
                                            dispatch_voiceprint.reset_failures();
                                            buffer.voiceprint_score = verdict.score;
                                            let _ = dispatch_host.issue_audio_command_with_context(
                                                buffer,
                                                Some(VoiceprintAuditStatus::VerifiedStandard),
                                                Some(is_follow_up),
                                            );
                                        }
                                        Err(_) | Ok(_) => {
                                            let failed_score = match outcome {
                                                Ok(v) => Some(f64::from(v.score)),
                                                Err(_) => None,
                                            };
                                            dispatch_host.record_audit_event(AuditAppendRequest {
                                                cmd_id: "wake_word_rejected".to_string(),
                                                command_text: "[voiceprint_rejected]".to_string(),
                                                voiceprint_status: VoiceprintAuditStatus::Failed,
                                                voiceprint_score: failed_score,
                                                handled_by: "voiceprint_gate".to_string(),
                                                action: "voiceprint_check".to_string(),
                                                outcome: AuditOutcomeKind::Rejected,
                                                reply_text: "Voiceprint below Standard Threshold."
                                                    .to_string(),
                                                error_code: None,
                                            });
                                            let (_count, hit_limit) =
                                                dispatch_voiceprint.record_failure();
                                            dispatch_voiceprint.release_on_standby();
                                            if hit_limit {
                                                if let Ok(epoch) =
                                                    dispatch_host.notify_voiceprint_auth_failure()
                                                {
                                                    if notice_duration > Duration::ZERO {
                                                        let clear_host = dispatch_host.clone();
                                                        thread::spawn(move || {
                                                            thread::sleep(notice_duration);
                                                            let _ = clear_host
                                                                .clear_auth_notice_if_epoch(epoch);
                                                        });
                                                    }
                                                }
                                            } else {
                                                let _ = dispatch_host.cancel_voice_listening();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        VoiceDispatchJob::CancelListening => {
                            if let Some((_, remaining)) = dispatch_host
                                .confirmation_engine()
                                .active_pending_with_remaining()
                            {
                                let _ = dispatch_host.ensure_confirmation_window(remaining);
                                continue;
                            }
                            dispatch_voiceprint.release_on_standby();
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
        let event_confirm_tx = confirm_tx.clone();
        let event_voiceprint = voiceprint.clone();
        let audio_runtime = Arc::new(StandbyAudioRuntime::start(
            audio_adapter.clone(),
            machine,
            move |event| match event {
                StandbyAudioEvent::WakeWordDetected { .. } => {
                    // Dispatch capture & parallel Sidecar prewarm immediately; load WeSpeaker CAM++
                    // off the real-time audio worker thread so VAD draining never stalls.
                    enqueue_capture_start(&event_host, &event_tx, CommandTrigger::WakeWord);
                    let vp = event_voiceprint.clone();
                    let epoch = vp.load_epoch();
                    let _ = std::thread::Builder::new()
                        .name("ultron-campp-prewarm".to_string())
                        .spawn(move || {
                            let _ = vp.prepare_on_wake_word_if_epoch(epoch);
                        });
                }
                StandbyAudioEvent::PushToTalkStarted => {
                    enqueue_capture_start(&event_host, &event_tx, CommandTrigger::PushToTalk);
                }
                StandbyAudioEvent::CommandCaptured { buffer, trigger } => {
                    if let Some(pending) = event_host.confirmation_engine().active_pending() {
                        let _ = event_confirm_tx.send(VoiceConfirmJob::Evaluate {
                            action_id: pending.action_id,
                            buffer,
                        });
                    } else {
                        let _ = event_tx.send(VoiceDispatchJob::HandleCapturedCommand {
                            buffer,
                            trigger,
                        });
                    }
                }
                StandbyAudioEvent::CaptureDiscarded { .. }
                | StandbyAudioEvent::FollowUpExpired => {
                    if let Some((_, remaining)) = event_host
                        .confirmation_engine()
                        .active_pending_with_remaining()
                    {
                        let _ = event_confirm_tx.send(VoiceConfirmJob::EnsureWindow(remaining));
                    } else {
                        let _ = event_tx.send(VoiceDispatchJob::CancelListening);
                    }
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
                let confirm_host = host.clone();
                let confirm_cb = Arc::new(move |source| {
                    let _ = confirm_host.submit_confirm_hotkey(source);
                });
                match PushToTalkMonitor::start_with_safety_hooks(
                    adapter,
                    options.ptt_hotkey,
                    options.kill_switch,
                    Some((ConfirmHotkey::default(), confirm_cb)),
                    move |ptt_event| match ptt_event {
                        PushToTalkEvent::Pressed => {
                            let _ = ptt_runtime.begin_push_to_talk();
                        }
                        PushToTalkEvent::Released => {
                            let _ = ptt_runtime.end_push_to_talk();
                        }
                    },
                ) {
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
            audio_adapter,
            audio_runtime,
            voiceprint,
            wake_word_models_available,
            enrollment_lock: Mutex::new(()),
            enrollment_draft: Mutex::new(Vec::new()),
            ptt_monitor: Mutex::new(ptt_monitor),
            job_tx: Mutex::new(Some(job_tx)),
            dispatch_worker: Mutex::new(Some(dispatch_worker)),
            confirm_tx: Mutex::new(Some(confirm_tx)),
            confirm_worker: Mutex::new(Some(confirm_worker)),
        })
    }

    pub fn start_system(
        host: Arc<UltronHost>,
        config_dir: &Path,
        resource_dir: Option<&Path>,
    ) -> Result<Self, VoiceError> {
        Self::start_system_with_kill_switch(host, config_dir, resource_dir, None)
    }

    pub fn start_system_with_kill_switch(
        host: Arc<UltronHost>,
        config_dir: &Path,
        resource_dir: Option<&Path>,
        kill_switch: Option<KillSwitchMonitor>,
    ) -> Result<Self, VoiceError> {
        let (vad, wake_word, wake_models_present): (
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

        let profile = Arc::new(VoiceprintProfileStore::load_or_default(
            config_dir.join("voiceprint.json"),
        )?);
        let campp_path = discover_voiceprint_model(resource_dir);
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            FileVoiceprintModelFactory::new(campp_path),
        )));
        let voiceprint_gate = Arc::new(VoiceprintGate::new(
            profile,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ));

        let wake_word_ready = wake_models_present && voiceprint_gate.can_use_wake_word();
        let start_paused = !wake_word_ready;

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
                    wake_word_available: wake_word_ready,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch,
                voiceprint: voiceprint_gate,
                wake_word_models_available: wake_models_present,
                auth_notice_duration: Duration::from_secs(4),
                start_paused,
            },
        )
    }

    pub fn voiceprint_status(&self) -> VoiceprintUiSnapshot {
        let recorded = self
            .enrollment_draft
            .lock()
            .map(|d| d.len())
            .unwrap_or(0);
        let snap = self.voiceprint.snapshot();
        VoiceprintUiSnapshot {
            status: snap.status,
            enrolled_at_epoch_ms: snap.enrolled_at_epoch_ms,
            phrases_required: snap.phrases_required,
            phrases_recorded: if snap.status == VoiceprintStatus::Enrolled && recorded == 0 {
                snap.phrases_required
            } else {
                recorded
            },
            standard_threshold: snap.standard_threshold,
            strict_threshold: snap.strict_threshold,
            model_available: snap.model_available,
            wake_word_models_available: self.wake_word_models_available,
        }
    }

    pub fn set_voiceprint_thresholds(&self, standard: f32, strict: f32) -> Result<(), VoiceError> {
        self.voiceprint.set_thresholds(standard, strict)?;
        Ok(())
    }

    fn clear_enrollment_draft(&self) {
        if let Ok(mut draft) = self.enrollment_draft.lock() {
            draft.clear();
        }
    }

    pub fn record_voiceprint_phrase(&self) -> Result<VoiceprintUiSnapshot, VoiceError> {
        let _enroll_guard = self
            .enrollment_lock
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?;
        if !self.voiceprint.is_model_available() {
            return Err(VoiceError::Audio(AudioError::Onnx(
                "WeSpeaker CAM++ model (voxceleb_CAM++.onnx) not installed".to_string(),
            )));
        }

        let was_paused = self.audio_runtime.is_paused();
        if !was_paused {
            let _ = self.audio_runtime.set_paused(true);
        }
        let mut pause_guard = EnrollmentPauseGuard {
            runtime: &self.audio_runtime,
            restore_on_drop: !was_paused,
        };

        let pcm_i16 = capture_phrase_samples_16k(
            &*self.audio_adapter,
            16_000,
            8_000,
            Duration::from_secs(5),
        )?;

        let embedding = self.voiceprint.extract_enrollment_embedding(&pcm_i16)?;

        let completed_embeddings = {
            let mut draft = self
                .enrollment_draft
                .lock()
                .map_err(|_| AudioError::LockPoisoned)?;
            draft.push(embedding);
            if draft.len() >= ENROLLMENT_PHRASE_COUNT {
                let batch = draft.drain(..ENROLLMENT_PHRASE_COUNT).collect::<Vec<_>>();
                Some(batch)
            } else {
                None
            }
        };

        if let Some(batch) = completed_embeddings {
            let _ = self.voiceprint.enroll_embeddings(&batch)?;
            let wake_word_ready =
                self.wake_word_models_available && self.voiceprint.can_use_wake_word();
            let _ = self.audio_runtime.set_wake_word_enabled(wake_word_ready);
            pause_guard.restore_on_drop = false;
            let resumed = wake_word_ready && self.audio_runtime.set_paused(false).is_ok();
            let _ = self.host.sync_paused_state(!resumed);
        }
        Ok(self.voiceprint_status())
    }

    pub fn cancel_voiceprint_enrollment(&self) -> Result<VoiceprintUiSnapshot, VoiceError> {
        let _enroll_guard = self
            .enrollment_lock
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?;
        self.clear_enrollment_draft();
        self.voiceprint.release_on_standby();
        Ok(self.voiceprint_status())
    }

    fn disable_wake_word_and_pause(&self) {
        self.voiceprint.release_on_standby();
        let _ = self.audio_runtime.set_wake_word_enabled(false);
        let _ = self.audio_runtime.set_paused(true);
        let _ = self.host.sync_paused_state(true);
    }

    pub fn skip_voiceprint_enrollment(&self) -> Result<VoiceprintUiSnapshot, VoiceError> {
        let _enroll_guard = self
            .enrollment_lock
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?;
        self.clear_enrollment_draft();
        self.voiceprint.skip_enrollment()?;
        self.disable_wake_word_and_pause();
        Ok(self.voiceprint_status())
    }

    pub fn clear_voiceprint_enrollment(&self) -> Result<VoiceprintUiSnapshot, VoiceError> {
        let _enroll_guard = self
            .enrollment_lock
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?;
        self.clear_enrollment_draft();
        self.voiceprint.clear_enrollment()?;
        self.disable_wake_word_and_pause();
        Ok(self.voiceprint_status())
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.ptt_monitor.lock() {
            *guard = None;
        }
        let _ = self
            .host
            .set_audio_capture_controller(Arc::new(NoopAudioCaptureController));
        let _ = self.audio_runtime.set_paused(true);
        self.voiceprint.release_on_standby();
        if let Ok(mut guard) = self.confirm_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(VoiceConfirmJob::Shutdown);
            }
        }
        if let Ok(mut guard) = self.confirm_worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
        if let Ok(mut guard) = self.job_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(VoiceDispatchJob::Shutdown);
            }
        }
        if let Ok(mut guard) = self.dispatch_worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for VoicePipeline {
    fn drop(&mut self) {
        self.shutdown();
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
                            needs_follow_up: false,
                            chosen_target: None,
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
                            needs_follow_up: false,
                            chosen_target: None,
                        },
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Standby, "", ""),
                    ))));
                }
                IpcOutbound::AuditAppend { id, .. } => {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::AuditAppendResult(
                        crate::ipc::AuditAppendResultPayload {
                            id: id.clone(),
                            ok: true,
                        },
                    ))));
                }
                IpcOutbound::CommandExecute { .. }
                | IpcOutbound::OsToolResponse(_)
                | IpcOutbound::AudioTranscribe { .. }
                | IpcOutbound::AudioSynthesize { .. }
                | IpcOutbound::AuditQuery { .. }
                | IpcOutbound::AuditPurge { .. } => {}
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

    fn make_test_voiceprint_gate(enrolled: bool) -> Arc<VoiceprintGate> {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("ultron-voice-helper-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&path).unwrap());
        let owner = vp_unit_vec(0);
        if enrolled {
            let _ = store.enroll_embeddings(&[owner.clone(), owner.clone(), owner.clone()], true);
        }
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            MutableVoiceprintFactory {
                next_vec: Arc::new(Mutex::new(owner)),
            },
        )));
        let _ = std::fs::remove_file(&path);
        Arc::new(VoiceprintGate::new(
            store,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ))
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
                    follow_up_duration: Duration::from_millis(80),
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch: None,
                voiceprint: make_test_voiceprint_gate(true),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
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
                kill_switch: None,
                voiceprint: make_test_voiceprint_gate(true),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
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
                kill_switch: None,
                voiceprint: make_test_voiceprint_gate(false),
                wake_word_models_available: false,
                auth_notice_duration: Duration::from_millis(60),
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
                kill_switch: None,
                voiceprint: make_test_voiceprint_gate(true),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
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

    struct MutableVoiceprintEmbedder(Arc<Mutex<Vec<f32>>>);
    impl crate::audio::voiceprint::VoiceprintEmbedder for MutableVoiceprintEmbedder {
        fn embed_pcm_i16(&mut self, _samples: &[i16]) -> Result<Vec<f32>, AudioError> {
            Ok(self.0.lock().unwrap().clone())
        }
    }

    struct MutableVoiceprintFactory {
        next_vec: Arc<Mutex<Vec<f32>>>,
    }
    impl crate::audio::voiceprint::VoiceprintModelFactory for MutableVoiceprintFactory {
        fn load(&self) -> Result<Box<dyn crate::audio::voiceprint::VoiceprintEmbedder>, AudioError> {
            Ok(Box::new(MutableVoiceprintEmbedder(self.next_vec.clone())))
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    fn vp_unit_vec(primary: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; crate::audio::voiceprint::WESPEAKER_EMBEDDING_DIM];
        v[primary] = 1.0;
        v
    }

    #[test]
    fn wake_word_lazy_loads_campp_ignores_below_standard_and_suggests_ptt_after_three_failures() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-vp-gate-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        let owner = vp_unit_vec(0);
        store
            .enroll_embeddings(&[owner.clone(), owner.clone(), owner], true)
            .unwrap();

        let next_vec = Arc::new(Mutex::new(vp_unit_vec(1)));
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            MutableVoiceprintFactory {
                next_vec: next_vec.clone(),
            },
        )));
        let gate = Arc::new(VoiceprintGate::new(
            store,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ));

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport.clone(), hud.clone()));
        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            None,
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
                    end_of_speech_silence_frames: 2,
                    min_command_samples: 512,
                    follow_up_duration: Duration::from_millis(80),
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch: None,
                voiceprint: gate.clone(),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(80),
                start_paused: false,
            },
        )
        .expect("start voice pipeline");

        assert!(!gate.is_model_loaded());

        for attempt in 1..=3 {
            audio_adapter.push_samples(&vec![0.5f32; 2_560]);
            let deadline = Instant::now() + Duration::from_secs(2);
            while !gate.is_model_loaded() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(gate.is_model_loaded(), "Wake Word must lazy-load CAM++");

            audio_adapter.push_samples(&vec![0.4f32; 1_536]);
            audio_adapter.push_samples(&vec![0.0f32; 1_536]);

            let deadline = Instant::now() + Duration::from_secs(2);
            while gate.consecutive_failures() < attempt && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(gate.consecutive_failures(), attempt);
            assert!(
                transport
                    .outbound_messages()
                    .iter()
                    .all(|m| !matches!(m, IpcOutbound::AudioCommandStream { .. })),
                "unverified commands must never reach Sidecar"
            );

            let deadline = Instant::now() + Duration::from_secs(2);
            while gate.is_model_loaded() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!gate.is_model_loaded(), "CAM++ must unload on Standby return");

            if attempt < 3 {
                assert!(host.current_state().notice.is_none());
            } else {
                let notice = host.current_state().notice.expect("3rd failure shows suggestion");
                assert!(notice.contains("Push-to-Talk"));
                assert!(hud.is_hud_active());
            }
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        while hud.is_hud_active() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hud.is_hud_active());

        let _ = std::fs::remove_file(&vp_path);
    }

    #[test]
    fn verified_command_opens_follow_up_enforces_standard_threshold_and_expires_to_standby() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-vp-followup-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        let owner = vp_unit_vec(0);
        store
            .enroll_embeddings(&[owner.clone(), owner.clone(), owner], true)
            .unwrap();

        let next_vec = Arc::new(Mutex::new(vp_unit_vec(0)));
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            MutableVoiceprintFactory {
                next_vec: next_vec.clone(),
            },
        )));
        let gate = Arc::new(VoiceprintGate::new(
            store,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ));

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport.clone(), hud.clone()));
        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            None,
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
                    end_of_speech_silence_frames: 2,
                    min_command_samples: 512,
                    follow_up_duration: Duration::from_millis(300),
                    follow_up_window_frames: 20,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch: None,
                voiceprint: gate.clone(),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
                start_paused: false,
            },
        )
        .expect("start voice pipeline");

        audio_adapter.push_samples(&vec![0.5f32; 2_560]);
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);

        let deadline = Instant::now() + Duration::from_secs(2);
        while (transport
            .outbound_messages()
            .iter()
            .filter(|m| matches!(m, IpcOutbound::AudioCommandStream { .. }))
            .count()
            < 1
            || host.current_state().detail != "Follow-up listening...")
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.current_state().detail, "Follow-up listening...");
        assert!(gate.is_model_loaded());

        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);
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
        assert_eq!(
            transport
                .outbound_messages()
                .iter()
                .filter(|m| matches!(m, IpcOutbound::AudioCommandStream { .. }))
                .count(),
            2
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while (hud.is_hud_active() || gate.is_model_loaded()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hud.is_hud_active());
        assert!(!gate.is_model_loaded());

        let _ = std::fs::remove_file(&vp_path);
    }

    #[test]
    fn three_phrase_enrollment_and_skip_control_wake_word_and_paused_mode() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-vp-enroll-flow-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        let next_vec = Arc::new(Mutex::new(vp_unit_vec(0)));
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            MutableVoiceprintFactory { next_vec },
        )));
        let gate = Arc::new(VoiceprintGate::new(
            store,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ));

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport, hud));
        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());

        let pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            None,
            VoicePipelineOptions {
                vad: Box::new(EnergyVad),
                wake_word: Box::new(ThresholdWakeWord {
                    trigger_after_calls: 99,
                    calls: 0,
                }),
                audio_config: StandbyAudioConfig {
                    wake_word_available: false,
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch: None,
                voiceprint: gate.clone(),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
                start_paused: true,
            },
        )
        .expect("start unenrolled pipeline");

        assert_eq!(host.current_state().state, UltronState::Paused);
        assert_eq!(audio_adapter.active_streams(), 0);
        assert!(host.toggle_pause().is_err());

        for phrase in 1..=3 {
            let feeder = audio_adapter.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                feeder.push_samples(&vec![0.4f32; 16_000]);
            });
            let snap = pipeline
                .record_voiceprint_phrase()
                .expect("record enrollment phrase");
            if phrase < 3 {
                assert_eq!(snap.phrases_recorded, phrase);
                assert_eq!(snap.status, VoiceprintStatus::Unenrolled);
            } else {
                assert_eq!(snap.status, VoiceprintStatus::Enrolled);
                assert_eq!(snap.phrases_recorded, 3);
            }
        }
        assert!(!gate.is_model_loaded());

        let skipped = pipeline
            .skip_voiceprint_enrollment()
            .expect("skip enrollment");
        assert_eq!(skipped.status, VoiceprintStatus::SkippedPttOnly);
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert_eq!(audio_adapter.active_streams(), 0);

        let _ = std::fs::remove_file(&vp_path);
    }

    #[test]
    fn enrollment_error_during_standby_unloads_campp_and_restores_standby_stream() {
        struct FailingOnSecondEmbedFactory;
        struct ShortRejectEmbedder;
        impl crate::audio::voiceprint::VoiceprintEmbedder for ShortRejectEmbedder {
            fn embed_pcm_i16(&mut self, _samples: &[i16]) -> Result<Vec<f32>, AudioError> {
                Err(AudioError::Onnx("simulated embedder error".to_string()))
            }
        }
        impl crate::audio::voiceprint::VoiceprintModelFactory for FailingOnSecondEmbedFactory {
            fn load(&self) -> Result<Box<dyn crate::audio::voiceprint::VoiceprintEmbedder>, AudioError> {
                Ok(Box::new(ShortRejectEmbedder))
            }
            fn is_available(&self) -> bool {
                true
            }
        }

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-vp-err-restore-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        let owner = vp_unit_vec(0);
        store
            .enroll_embeddings(&[owner.clone(), owner.clone(), owner], true)
            .unwrap();

        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            FailingOnSecondEmbedFactory,
        )));
        let gate = Arc::new(VoiceprintGate::new(
            store,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ));

        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let transport = Arc::new(AutoTransport::new());
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, transport, hud));
        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());

        let pipeline = VoicePipeline::start(
            host,
            audio_adapter.clone(),
            None,
            VoicePipelineOptions {
                vad: Box::new(EnergyVad),
                wake_word: Box::new(ThresholdWakeWord {
                    trigger_after_calls: 99,
                    calls: 0,
                }),
                audio_config: StandbyAudioConfig::default(),
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch: None,
                voiceprint: gate.clone(),
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
                start_paused: false,
            },
        )
        .expect("start standby pipeline");
        assert_eq!(audio_adapter.active_streams(), 1);

        let feeder = audio_adapter.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            feeder.push_samples(&vec![0.0f32; 4_000]);
            feeder.push_samples(&vec![0.4f32; 16_000]);
        });
        assert!(pipeline.record_voiceprint_phrase().is_err());
        assert!(
            !gate.is_model_loaded(),
            "CAM++ must unload even when enrollment embedding fails"
        );
        assert_eq!(
            audio_adapter.active_streams(),
            1,
            "Standby microphone stream must restore when re-enrollment phrase fails"
        );

        let _ = std::fs::remove_file(&vp_path);
    }

    #[test]
    fn voice_confirmation_enforces_strict_voiceprint_stt_intent_and_retries_in_window() {
        use crate::host::ToolExecutor;
        use crate::ipc::{AudioTranscribeResult, OsToolRequest, OsToolStatus};
        use crate::safety::{
            ConfirmationChannel, ConfirmationGateEngine, DeviceAuthError, DeviceAuthenticator,
        };
        use std::collections::VecDeque;

        struct OkDeviceAuth;
        impl DeviceAuthenticator for OkDeviceAuth {
            fn authenticate_owner(&self, _: &str) -> Result<(), DeviceAuthError> {
                Ok(())
            }
        }

        struct RecordingSensitiveExecutor(Arc<Mutex<Vec<String>>>);
        impl ToolExecutor for RecordingSensitiveExecutor {
            fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
                self.0.lock().unwrap().push(request.action_label.clone());
                Ok(format!("Executed {}", request.action_label))
            }
        }

        struct ScriptedConfirmTransport {
            outbound: Arc<Mutex<Vec<IpcOutbound>>>,
            stt_results: Arc<Mutex<VecDeque<Result<String, String>>>>,
            tool_responses: Arc<Mutex<Vec<crate::ipc::OsToolResponse>>>,
        }

        struct ScriptedConfirmSender {
            outbound: Arc<Mutex<Vec<IpcOutbound>>>,
            inbound_tx: mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
            stt_results: Arc<Mutex<VecDeque<Result<String, String>>>>,
            tool_responses: Arc<Mutex<Vec<crate::ipc::OsToolResponse>>>,
            active_cmd_id: Arc<Mutex<Option<String>>>,
        }

        impl IpcSender for ScriptedConfirmSender {
            fn send(&self, message: &IpcOutbound) -> Result<(), IpcError> {
                self.outbound.lock().unwrap().push(message.clone());
                match message {
                    IpcOutbound::ConfigSync { .. } => {
                        let _ = self.inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced)));
                    }
                    IpcOutbound::AudioCommandStream { id, .. } => {
                        *self.active_cmd_id.lock().unwrap() = Some(id.clone());
                        let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                            UiStateUpdate::new(UltronState::Thinking, "Trash secret.txt", ""),
                        ))));
                        let _ = self.inbound_tx.send(Ok(Some(IpcInbound::OsToolRequest(
                            OsToolRequest {
                                request_id: format!("req-{id}"),
                                tool_name: "trash_file".to_string(),
                                operation: Some("trash".to_string()),
                                action_label: "Trash ~/Desktop/secret.txt".to_string(),
                                arguments: Some(serde_json::json!({"path": "~/Desktop/secret.txt"})),
                                ..Default::default()
                            },
                        ))));
                    }
                    IpcOutbound::AudioTranscribe { id, .. } => {
                        let next = self
                            .stt_results
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| Err("no queued stt result".to_string()));
                        let res = match next {
                            Ok(text) => AudioTranscribeResult {
                                id: id.clone(),
                                text,
                                language: Some("en".to_string()),
                                error_code: None,
                                error: None,
                            },
                            Err(err) => AudioTranscribeResult {
                                id: id.clone(),
                                text: String::new(),
                                language: None,
                                error_code: Some("stt_network_error".to_string()),
                                error: Some(err),
                            },
                        };
                        let _ = self
                            .inbound_tx
                            .send(Ok(Some(IpcInbound::AudioTranscribeResult(res))));
                    }
                    IpcOutbound::OsToolResponse(resp) => {
                        self.tool_responses.lock().unwrap().push(resp.clone());
                        let cmd_id = self
                            .active_cmd_id
                            .lock()
                            .unwrap()
                            .take()
                            .unwrap_or_default();
                        let aborted = matches!(
                            resp.status,
                            OsToolStatus::Rejected | OsToolStatus::TimedOut
                        );
                        let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                            CommandResult {
                                id: cmd_id,
                                handled_by: "router".to_string(),
                                action: "tool_call".to_string(),
                                language: "en".to_string(),
                                reply: resp.summary.clone(),
                                aborted,
                                tool_name: Some("trash_file".to_string()),
                                tool_arguments: None,
                                tool_tier: Some(1),
                                slot_used: None,
                                error_code: if resp.status == OsToolStatus::Rejected {
                                    Some("confirmation_rejected".to_string())
                                } else {
                                    None
                                },
                                transcript: Some("Trash secret.txt".to_string()),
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
                    IpcOutbound::AuditAppend { id, .. } => {
                        let _ = self.inbound_tx.send(Ok(Some(IpcInbound::AuditAppendResult(
                            crate::ipc::AuditAppendResultPayload {
                                id: id.clone(),
                                ok: true,
                            },
                        ))));
                    }
                    _ => {}
                }
                Ok(())
            }
        }

        impl IpcTransport for ScriptedConfirmTransport {
            fn connect(&self, _port: u16, _token: &str) -> Result<IpcConnection, IpcError> {
                let (tx, rx) = mpsc::channel();
                Ok((
                    Arc::new(ScriptedConfirmSender {
                        outbound: self.outbound.clone(),
                        inbound_tx: tx,
                        stt_results: self.stt_results.clone(),
                        tool_responses: self.tool_responses.clone(),
                        active_cmd_id: Arc::new(Mutex::new(None)),
                    }),
                    Box::new(AutoReceiver { rx }),
                ))
            }
        }

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vp_path = std::env::temp_dir().join(format!("ultron-vp-confirm-retry-{uniq}.json"));
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&vp_path).unwrap());
        let owner = vp_unit_vec(0);
        store
            .enroll_embeddings(&[owner.clone(), owner.clone(), owner], true)
            .unwrap();

        let next_vec = Arc::new(Mutex::new(vp_unit_vec(0)));
        let verifier = Arc::new(LazyVoiceprintVerifier::new(Arc::new(
            MutableVoiceprintFactory {
                next_vec: next_vec.clone(),
            },
        )));
        let gate = Arc::new(VoiceprintGate::new(
            store,
            verifier,
            DEFAULT_CONSECUTIVE_FAILURE_LIMIT,
        ));

        let executed = Arc::new(Mutex::new(Vec::new()));
        let stt_results = Arc::new(Mutex::new(VecDeque::from([
            Ok("Wait, what did you say?".to_string()),
            Err("upstream timeout".to_string()),
            Ok("No, cancel.".to_string()),
            Ok("Yes, confirm.".to_string()),
        ])));
        let tool_responses = Arc::new(Mutex::new(Vec::new()));
        let outbound = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(ScriptedConfirmTransport {
            outbound: outbound.clone(),
            stt_results,
            tool_responses: tool_responses.clone(),
        });

        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(5),
            Arc::new(OkDeviceAuth),
        ));
        let launcher = Arc::new(FakeLauncher::new());
        let sidecar = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        let hud = Arc::new(TestHudHost::new());
        let host = Arc::new(
            UltronHost::new(sidecar, transport, hud)
                .with_confirmation_engine(engine.clone())
                .with_tool_executor(Arc::new(RecordingSensitiveExecutor(executed.clone()))),
        );
        let audio_adapter = Arc::new(FakeAudioInputAdapter::new());

        let _pipeline = VoicePipeline::start(
            host.clone(),
            audio_adapter.clone(),
            None,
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
                    end_of_speech_silence_frames: 2,
                    min_command_samples: 512,
                    follow_up_window_frames: 4, // short follow-up must NOT cut off confirmation window
                    follow_up_duration: Duration::from_millis(80),
                    ..Default::default()
                },
                ptt_hotkey: PushToTalkHotkey::default(),
                kill_switch: None,
                voiceprint: gate,
                wake_word_models_available: true,
                auth_notice_duration: Duration::from_millis(60),
                start_paused: false,
            },
        )
        .expect("start voice pipeline");

        // --- Command 1: ambiguous + STT failure + imposter fail fast -> then "No, cancel." rejects ---
        audio_adapter.push_samples(&vec![0.5f32; 2_560]);
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);

        let dl = Instant::now() + Duration::from_secs(3);
        while engine.active_pending().is_none() && Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(engine.active_pending().is_some(), "confirmation gate should be pending");

        // 1a) Below-strict voiceprint fails fast WITHOUT calling audio.transcribe
        *next_vec.lock().unwrap() = vp_unit_vec(1);
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(
            outbound
                .lock()
                .unwrap()
                .iter()
                .filter(|m| matches!(m, IpcOutbound::AudioTranscribe { .. }))
                .count(),
            0,
            "failed Strict Voiceprint must fail fast without wasting Cloud STT"
        );
        assert!(engine.active_pending().is_some(), "failed voiceprint must keep gate open");

        // 1b) Strict Voiceprint passes + Ambiguous transcript -> fails closed & keeps listening (no Wake Word!)
        *next_vec.lock().unwrap() = vp_unit_vec(0);
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);
        let dl = Instant::now() + Duration::from_secs(2);
        while outbound
            .lock()
            .unwrap()
            .iter()
            .filter(|m| matches!(m, IpcOutbound::AudioTranscribe { .. }))
            .count()
            < 1
            && Instant::now() < dl
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(80));
        assert!(engine.active_pending().is_some(), "ambiguous speech must keep gate open");
        assert!(executed.lock().unwrap().is_empty());

        // 1c) Strict Voiceprint passes + STT failure -> fails closed & keeps listening (no Wake Word!)
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);
        let dl = Instant::now() + Duration::from_secs(2);
        while outbound
            .lock()
            .unwrap()
            .iter()
            .filter(|m| matches!(m, IpcOutbound::AudioTranscribe { .. }))
            .count()
            < 2
            && Instant::now() < dl
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(80));
        assert!(engine.active_pending().is_some(), "STT error must fail closed and keep gate open");
        assert!(executed.lock().unwrap().is_empty());

        // 1d) Strict Voiceprint passes + "No, cancel." -> immediately rejects & cancels!
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);
        let dl = Instant::now() + Duration::from_secs(3);
        while tool_responses.lock().unwrap().is_empty() && Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(tool_responses.lock().unwrap().len(), 1);
        assert_eq!(tool_responses.lock().unwrap()[0].status, OsToolStatus::Rejected);
        assert!(
            executed.lock().unwrap().is_empty(),
            "spoken rejection must NEVER execute Sensitive action"
        );

        // --- Command 2: Wake Word + Command -> "Yes, confirm." approves & executes ---
        std::thread::sleep(Duration::from_millis(120)); // wait for follow-up / standby settle
        audio_adapter.push_samples(&vec![0.5f32; 2_560]);
        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);

        let dl = Instant::now() + Duration::from_secs(3);
        while engine.active_pending().is_none() && Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(engine.active_pending().is_some());

        audio_adapter.push_samples(&vec![0.4f32; 1_536]);
        audio_adapter.push_samples(&vec![0.0f32; 1_536]);
        let dl = Instant::now() + Duration::from_secs(3);
        while tool_responses.lock().unwrap().len() < 2 && Instant::now() < dl {
            std::thread::sleep(Duration::from_millis(10));
        }
        let responses = tool_responses.lock().unwrap();
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[1].status, OsToolStatus::Executed);
        assert_eq!(
            responses[1].confirmed_by,
            Some(ConfirmationChannel::StrictVoice)
        );
        assert_eq!(*executed.lock().unwrap(), vec!["Trash ~/Desktop/secret.txt"]);

        let _ = std::fs::remove_file(&vp_path);
    }
}
