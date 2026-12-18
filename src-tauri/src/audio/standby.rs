use super::capture::{AudioInputAdapter, AudioInputStream, MonoResampler16k};
use super::mel::OWW_CHUNK_SAMPLES;
use super::preroll::{f32_to_i16_pcm, PreRollRingBuffer, DEFAULT_PREROLL_SAMPLES};
use super::vad::{VadDetector, VAD_FRAME_SAMPLES};
use super::wakeword::WakeWordDetector;
use super::{AudioError, PostVadAudioBuffer};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapRb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandTrigger {
    WakeWord,
    PushToTalk,
    FollowUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardReason {
    TooShort,
    NoSpeechTimeout,
    InvalidBuffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandbyListeningMode {
    Standby,
    CapturingWakeCommand,
    FollowUpWindow,
    CapturingPushToTalk,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestingMode {
    Standby,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapturePhase {
    Inactive,
    CapturingWakeCommand,
    FollowUpWindow,
    CapturingPushToTalk,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StandbyAudioEvent {
    WakeWordDetected {
        score: f32,
    },
    PushToTalkStarted,
    CommandCaptured {
        buffer: PostVadAudioBuffer,
        trigger: CommandTrigger,
    },
    CaptureDiscarded {
        trigger: CommandTrigger,
        reason: DiscardReason,
    },
    FollowUpExpired,
}

#[derive(Debug, Clone)]
pub struct StandbyAudioConfig {
    pub vad_threshold: f32,
    pub wake_word_threshold: f32,
    pub pre_roll_samples: usize,
    pub command_onset_padding_samples: usize,
    pub vad_hangover_frames: usize,
    pub end_of_speech_silence_frames: usize,
    pub no_speech_timeout_frames: usize,
    pub follow_up_window_frames: usize,
    pub follow_up_duration: Duration,
    pub min_command_samples: usize,
    pub max_command_samples: usize,
    pub wake_word_available: bool,
}

impl Default for StandbyAudioConfig {
    fn default() -> Self {
        Self {
            vad_threshold: 0.5,
            wake_word_threshold: 0.5,
            pre_roll_samples: DEFAULT_PREROLL_SAMPLES,
            command_onset_padding_samples: 5_120, // 320 ms command-onset safety cushion
            vad_hangover_frames: 15,              // ~480 ms
            end_of_speech_silence_frames: 25,     // ~800 ms
            no_speech_timeout_frames: 125,        // ~4.0 s if no command follows wake word
            follow_up_window_frames: 250,         // ~8.0 s follow-up window @ 32 ms/frame
            follow_up_duration: Duration::from_secs(8),
            min_command_samples: 3_200,           // 200 ms
            max_command_samples: 15 * 16_000,     // 15 s
            wake_word_available: true,
        }
    }
}

#[derive(Default)]
struct ActiveCommandCapture {
    samples: Vec<f32>,
    speech_seen: bool,
    silence_frames: usize,
    frames_before_speech: usize,
}

impl ActiveCommandCapture {
    fn clear(&mut self) {
        self.samples.clear();
        self.speech_seen = false;
        self.silence_frames = 0;
        self.frames_before_speech = 0;
    }

    fn append_bounded(&mut self, samples: &[f32], max_samples: usize) {
        let remaining = max_samples.saturating_sub(self.samples.len());
        if remaining > 0 {
            let take = remaining.min(samples.len());
            self.samples.extend_from_slice(&samples[..take]);
        }
    }
}

pub struct StandbyAudioMachine {
    config: StandbyAudioConfig,
    vad: Box<dyn VadDetector>,
    wake_word: Box<dyn WakeWordDetector>,
    resting: RestingMode,
    phase: CapturePhase,
    pre_roll: PreRollRingBuffer,
    vad_pending: Vec<f32>,
    wakeword_pending: Vec<f32>,
    vad_gate_active: bool,
    vad_hangover_remaining: usize,
    confirmation_silence_frames_remaining: Option<usize>,
    capture: ActiveCommandCapture,
}

impl StandbyAudioMachine {
    pub fn new(
        config: StandbyAudioConfig,
        vad: Box<dyn VadDetector>,
        wake_word: Box<dyn WakeWordDetector>,
    ) -> Self {
        let pre_roll = PreRollRingBuffer::new(config.pre_roll_samples);
        let resting = if config.wake_word_available {
            RestingMode::Standby
        } else {
            RestingMode::Paused
        };
        Self {
            config,
            vad,
            wake_word,
            resting,
            phase: CapturePhase::Inactive,
            pre_roll,
            vad_pending: Vec::with_capacity(VAD_FRAME_SAMPLES * 2),
            wakeword_pending: Vec::with_capacity(OWW_CHUNK_SAMPLES * 4),
            vad_gate_active: false,
            vad_hangover_remaining: 0,
            confirmation_silence_frames_remaining: None,
            capture: ActiveCommandCapture::default(),
        }
    }

    pub fn mode(&self) -> StandbyListeningMode {
        match self.phase {
            CapturePhase::CapturingWakeCommand => StandbyListeningMode::CapturingWakeCommand,
            CapturePhase::FollowUpWindow => StandbyListeningMode::FollowUpWindow,
            CapturePhase::CapturingPushToTalk => StandbyListeningMode::CapturingPushToTalk,
            CapturePhase::Inactive => match self.resting {
                RestingMode::Standby => StandbyListeningMode::Standby,
                RestingMode::Paused => StandbyListeningMode::Paused,
            },
        }
    }

    pub fn is_paused(&self) -> bool {
        self.resting == RestingMode::Paused
    }

    pub fn wake_word_available(&self) -> bool {
        self.config.wake_word_available
    }

    pub fn pre_roll_len(&self) -> usize {
        self.pre_roll.len()
    }

    fn return_to_resting(&mut self) {
        self.confirmation_silence_frames_remaining = None;
        self.reset_detectors();
        self.phase = CapturePhase::Inactive;
    }

    pub fn set_wake_word_enabled(&mut self, enabled: bool) {
        self.config.wake_word_available = enabled;
        if !enabled {
            self.resting = RestingMode::Paused;
            if self.phase != CapturePhase::CapturingPushToTalk {
                self.return_to_resting();
            }
        }
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), AudioError> {
        if !paused && !self.config.wake_word_available {
            return Err(AudioError::Capture(
                "Wake Word models are unavailable; use Push-to-Talk".to_string(),
            ));
        }
        self.resting = if paused {
            RestingMode::Paused
        } else {
            RestingMode::Standby
        };
        self.return_to_resting();
        Ok(())
    }

    pub fn begin_push_to_talk(&mut self) -> Vec<StandbyAudioEvent> {
        if self.phase == CapturePhase::CapturingPushToTalk {
            return Vec::new();
        }
        self.reset_detectors();
        self.phase = CapturePhase::CapturingPushToTalk;
        vec![StandbyAudioEvent::PushToTalkStarted]
    }

    pub fn end_push_to_talk(&mut self) -> Vec<StandbyAudioEvent> {
        if self.phase != CapturePhase::CapturingPushToTalk {
            return Vec::new();
        }
        let event = self.finalize_command(CommandTrigger::PushToTalk);
        self.return_to_resting();
        vec![event]
    }

    pub fn follow_up_duration(&self) -> Duration {
        self.config.follow_up_duration
    }

    pub fn is_follow_up_speech_seen(&self) -> bool {
        self.phase == CapturePhase::FollowUpWindow && self.capture.speech_seen
    }

    pub fn abort_active_capture(&mut self) {
        self.return_to_resting();
    }

    pub fn begin_follow_up_window(&mut self) -> Result<(), AudioError> {
        if self.resting == RestingMode::Paused || !self.config.wake_word_available {
            return Err(AudioError::Capture(
                "cannot open Follow-up Window while Paused or without Wake Word".to_string(),
            ));
        }
        self.confirmation_silence_frames_remaining = None;
        self.reset_detectors();
        self.phase = CapturePhase::FollowUpWindow;
        Ok(())
    }

    pub fn begin_confirmation_window(&mut self, duration: Duration) {
        let frames = ((duration.as_millis() as usize).max(32)).div_ceil(32);
        self.confirmation_silence_frames_remaining = Some(frames);
        self.reset_detectors();
        self.phase = CapturePhase::FollowUpWindow;
    }

    pub fn expire_follow_up_window(&mut self) -> Option<StandbyAudioEvent> {
        if self.phase != CapturePhase::FollowUpWindow || self.capture.speech_seen {
            return None;
        }
        self.return_to_resting();
        Some(StandbyAudioEvent::FollowUpExpired)
    }

    pub fn push_16khz_samples(
        &mut self,
        samples: &[f32],
    ) -> Result<Vec<StandbyAudioEvent>, AudioError> {
        if samples.is_empty() || self.mode() == StandbyListeningMode::Paused {
            return Ok(Vec::new());
        }

        if self.phase == CapturePhase::CapturingPushToTalk {
            self.capture
                .append_bounded(samples, self.config.max_command_samples);
            return Ok(Vec::new());
        }

        let mut events = Vec::new();
        self.vad_pending.extend_from_slice(samples);

        while self.vad_pending.len() >= VAD_FRAME_SAMPLES {
            let frame: Vec<f32> = self.vad_pending.drain(..VAD_FRAME_SAMPLES).collect();
            match self.mode() {
                StandbyListeningMode::Standby => {
                    self.process_standby_frame(&frame, &mut events)?;
                }
                StandbyListeningMode::CapturingWakeCommand => {
                    self.process_wake_command_frame(&frame, &mut events)?;
                }
                StandbyListeningMode::FollowUpWindow => {
                    self.process_follow_up_frame(&frame, &mut events)?;
                }
                StandbyListeningMode::CapturingPushToTalk | StandbyListeningMode::Paused => {}
            }
        }

        Ok(events)
    }

    fn process_standby_frame(
        &mut self,
        frame: &[f32],
        events: &mut Vec<StandbyAudioEvent>,
    ) -> Result<(), AudioError> {
        self.pre_roll.push(frame);
        let prob = self.vad.speech_probability(frame)?;

        if prob >= self.config.vad_threshold {
            self.vad_hangover_remaining = self.config.vad_hangover_frames;
            if !self.vad_gate_active {
                self.vad_gate_active = true;
                self.wakeword_pending.clear();
                self.wakeword_pending.extend(self.pre_roll.snapshot());
            } else {
                self.wakeword_pending.extend_from_slice(frame);
            }
        } else if self.vad_hangover_remaining > 0 {
            self.vad_hangover_remaining -= 1;
            self.wakeword_pending.extend_from_slice(frame);
        } else if self.vad_gate_active {
            self.vad_gate_active = false;
            self.wakeword_pending.clear();
            self.wake_word.reset();
        }

        while self.wakeword_pending.len() >= OWW_CHUNK_SAMPLES {
            let chunk: Vec<f32> = self.wakeword_pending.drain(..OWW_CHUNK_SAMPLES).collect();
            let score = self.wake_word.process_chunk_1280(&chunk)?;
            if score >= self.config.wake_word_threshold {
                events.push(StandbyAudioEvent::WakeWordDetected { score });
                self.capture.clear();
                if self.config.command_onset_padding_samples > 0 {
                    // `pre_roll` already holds every frame up to this point in chronological order.
                    self.capture.samples.extend(
                        self.pre_roll
                            .snapshot_tail(self.config.command_onset_padding_samples),
                    );
                }
                self.wakeword_pending.clear();
                self.vad_gate_active = false;
                self.vad_hangover_remaining = 0;
                self.wake_word.reset();
                self.phase = CapturePhase::CapturingWakeCommand;
                break;
            }
        }

        Ok(())
    }

    fn process_wake_command_frame(
        &mut self,
        frame: &[f32],
        events: &mut Vec<StandbyAudioEvent>,
    ) -> Result<(), AudioError> {
        self.process_active_command_frame(frame, CommandTrigger::WakeWord, events)
    }

    fn process_follow_up_frame(
        &mut self,
        frame: &[f32],
        events: &mut Vec<StandbyAudioEvent>,
    ) -> Result<(), AudioError> {
        if !self.capture.speech_seen {
            self.pre_roll.push(frame);
            let prob = self.vad.speech_probability(frame)?;
            if prob >= self.config.vad_threshold {
                self.capture.speech_seen = true;
                self.capture.silence_frames = 0;
                if self.config.command_onset_padding_samples > 0 {
                    self.capture.samples.extend(
                        self.pre_roll
                            .snapshot_tail(self.config.command_onset_padding_samples),
                    );
                } else {
                    self.capture
                        .append_bounded(frame, self.config.max_command_samples);
                }
            } else if let Some(ref mut remaining) = self.confirmation_silence_frames_remaining {
                *remaining = remaining.saturating_sub(1);
                if *remaining == 0 {
                    events.push(StandbyAudioEvent::FollowUpExpired);
                    self.return_to_resting();
                }
            } else {
                self.capture.frames_before_speech += 1;
                if self.capture.frames_before_speech >= self.config.follow_up_window_frames {
                    events.push(StandbyAudioEvent::FollowUpExpired);
                    self.return_to_resting();
                }
            }
            return Ok(());
        }

        self.process_active_command_frame(frame, CommandTrigger::FollowUp, events)
    }

    fn process_active_command_frame(
        &mut self,
        frame: &[f32],
        trigger: CommandTrigger,
        events: &mut Vec<StandbyAudioEvent>,
    ) -> Result<(), AudioError> {
        self.capture
            .append_bounded(frame, self.config.max_command_samples);

        let prob = self.vad.speech_probability(frame)?;
        if prob >= self.config.vad_threshold {
            self.capture.speech_seen = true;
            self.capture.silence_frames = 0;
        } else if self.capture.speech_seen {
            self.capture.silence_frames += 1;
        } else {
            self.capture.frames_before_speech += 1;
        }

        let timed_out_waiting_for_command = trigger == CommandTrigger::WakeWord
            && !self.capture.speech_seen
            && self.capture.frames_before_speech >= self.config.no_speech_timeout_frames;
        let reached_max = self.capture.samples.len() >= self.config.max_command_samples;
        let reached_eos = self.capture.speech_seen
            && self.capture.silence_frames >= self.config.end_of_speech_silence_frames;

        if timed_out_waiting_for_command {
            events.push(StandbyAudioEvent::CaptureDiscarded {
                trigger,
                reason: DiscardReason::NoSpeechTimeout,
            });
            self.return_to_resting();
        } else if reached_max || reached_eos {
            events.push(self.finalize_command(trigger));
            if self.confirmation_silence_frames_remaining.is_some()
                && trigger == CommandTrigger::FollowUp
            {
                self.reset_detectors();
            } else {
                self.return_to_resting();
            }
        }

        Ok(())
    }

    fn finalize_command(&mut self, trigger: CommandTrigger) -> StandbyAudioEvent {
        let raw = std::mem::take(&mut self.capture.samples);
        if raw.len() < self.config.min_command_samples {
            return StandbyAudioEvent::CaptureDiscarded {
                trigger,
                reason: DiscardReason::TooShort,
            };
        }
        let pcm_i16 = f32_to_i16_pcm(&raw);
        // Push-to-Talk is explicitly Voiceprint-exempt (ADR-0001); Wake Word commands start at
        // unverified 0.0 until WeSpeaker CAM++ scoring is wired in #18.
        let voiceprint_score = match trigger {
            CommandTrigger::PushToTalk => 1.0,
            CommandTrigger::WakeWord | CommandTrigger::FollowUp => 0.0,
        };
        match PostVadAudioBuffer::from_i16_mono_16khz(&pcm_i16, voiceprint_score) {
            Ok(buffer) => StandbyAudioEvent::CommandCaptured { buffer, trigger },
            Err(_) => StandbyAudioEvent::CaptureDiscarded {
                trigger,
                reason: DiscardReason::InvalidBuffer,
            },
        }
    }

    fn reset_detectors(&mut self) {
        self.vad_pending.clear();
        self.wakeword_pending.clear();
        self.capture.clear();
        self.vad_gate_active = false;
        self.vad_hangover_remaining = 0;
        self.pre_roll.clear();
        self.vad.reset();
        self.wake_word.reset();
    }
}

pub type StandbyEventCallback = Arc<dyn Fn(StandbyAudioEvent) + Send + Sync>;

struct ActiveAudioStream {
    _stream: Box<dyn AudioInputStream>,
    consumer: HeapCons<f32>,
    resampler: MonoResampler16k,
}

struct RuntimeShared {
    machine: StandbyAudioMachine,
    active_stream: Option<ActiveAudioStream>,
    follow_up_deadline: Option<Instant>,
    confirmation_deadline: Option<Instant>,
}

const RINGBUF_CAPACITY_SAMPLES: usize = 48_000 * 4;

pub struct StandbyAudioRuntime {
    adapter: Arc<dyn AudioInputAdapter>,
    shared: Arc<Mutex<RuntimeShared>>,
    on_event: StandbyEventCallback,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl StandbyAudioRuntime {
    pub fn start(
        adapter: Arc<dyn AudioInputAdapter>,
        machine: StandbyAudioMachine,
        on_event: impl Fn(StandbyAudioEvent) + Send + Sync + 'static,
    ) -> Result<Self, AudioError> {
        let on_event: StandbyEventCallback = Arc::new(on_event);
        let stream = if machine.is_paused() {
            None
        } else {
            Some(Self::open_audio_stream(&*adapter)?)
        };

        let shared = Arc::new(Mutex::new(RuntimeShared {
            machine,
            active_stream: stream,
            follow_up_deadline: None,
            confirmation_deadline: None,
        }));
        let stop_flag = Arc::new(AtomicBool::new(false));

        let worker_shared = shared.clone();
        let worker_stop = stop_flag.clone();
        let worker_cb = on_event.clone();
        let worker = thread::spawn(move || {
            let mut scratch = vec![0.0f32; 4096];
            while !worker_stop.load(Ordering::SeqCst) {
                let events = {
                    let Ok(mut guard) = worker_shared.lock() else {
                        break;
                    };
                    let mut evs = Self::drain_stream_locked(&mut guard, &mut scratch);
                    if let Ok(ref mut list) = evs {
                        if let Some(expired) =
                            Self::check_follow_up_timeout_locked(&mut guard, Instant::now())
                        {
                            list.push(expired);
                        }
                    }
                    evs
                };

                match events {
                    Ok(evs) if !evs.is_empty() => {
                        for ev in evs {
                            worker_cb(ev);
                        }
                    }
                    Ok(_) => thread::sleep(Duration::from_millis(8)),
                    Err(err) => {
                        eprintln!("ULTRON audio worker error: {err}");
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        });

        Ok(Self {
            adapter,
            shared,
            on_event,
            stop_flag,
            worker: Some(worker),
        })
    }

    fn open_audio_stream(adapter: &dyn AudioInputAdapter) -> Result<ActiveAudioStream, AudioError> {
        let rb = HeapRb::<f32>::new(RINGBUF_CAPACITY_SAMPLES);
        let (mut producer, consumer) = rb.split();
        let (format, stream) = adapter.open_input_stream(Box::new(move |samples| {
            let _ = producer.push_slice(samples);
        }))?;
        let resampler = MonoResampler16k::new(format.sample_rate, format.channels)?;
        Ok(ActiveAudioStream {
            _stream: stream,
            consumer,
            resampler,
        })
    }

    fn drain_stream_locked(
        guard: &mut RuntimeShared,
        scratch: &mut [f32],
    ) -> Result<Vec<StandbyAudioEvent>, AudioError> {
        let mut all_events = Vec::new();
        loop {
            let popped = {
                let Some(stream) = guard.active_stream.as_mut() else {
                    break;
                };
                stream.consumer.pop_slice(scratch)
            };
            if popped == 0 {
                break;
            }
            let resampled = {
                let Some(stream) = guard.active_stream.as_mut() else {
                    break;
                };
                stream.resampler.push_interleaved(&scratch[..popped])?
            };
            if !resampled.is_empty() {
                all_events.extend(guard.machine.push_16khz_samples(&resampled)?);
            }
        }
        let _ = Self::clear_follow_up_deadline_if_inactive(guard);
        Ok(all_events)
    }

    fn clear_follow_up_deadline_if_inactive(guard: &mut RuntimeShared) -> bool {
        if guard.machine.mode() != StandbyListeningMode::FollowUpWindow {
            guard.follow_up_deadline = None;
            guard.confirmation_deadline = None;
            if guard.machine.is_paused() && guard.machine.mode() == StandbyListeningMode::Paused {
                guard.active_stream = None;
            }
            return true;
        }
        if guard.machine.is_follow_up_speech_seen() {
            guard.follow_up_deadline = None;
            return guard.confirmation_deadline.is_none();
        }
        false
    }

    fn check_follow_up_timeout_locked(
        guard: &mut RuntimeShared,
        now: Instant,
    ) -> Option<StandbyAudioEvent> {
        if Self::clear_follow_up_deadline_if_inactive(guard) {
            return None;
        }
        if let Some(deadline) = guard.confirmation_deadline {
            if now >= deadline && !guard.machine.is_follow_up_speech_seen() {
                guard.confirmation_deadline = None;
                let event = guard.machine.expire_follow_up_window();
                if guard.machine.is_paused() {
                    guard.active_stream = None;
                }
                return event;
            }
            return None;
        }
        let deadline = guard.follow_up_deadline?;
        if now >= deadline {
            guard.follow_up_deadline = None;
            let event = guard.machine.expire_follow_up_window();
            if guard.machine.is_paused() {
                guard.active_stream = None;
            }
            return event;
        }
        None
    }

    pub fn is_paused(&self) -> bool {
        self.shared
            .lock()
            .map(|g| g.machine.is_paused())
            .unwrap_or(false)
    }

    pub fn set_wake_word_enabled(&self, enabled: bool) -> Result<(), AudioError> {
        let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
        guard.machine.set_wake_word_enabled(enabled);
        if !enabled && guard.machine.mode() == StandbyListeningMode::Paused {
            guard.follow_up_deadline = None;
            guard.confirmation_deadline = None;
            guard.active_stream = None;
        }
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), AudioError> {
        let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
        if paused {
            guard.follow_up_deadline = None;
            guard.confirmation_deadline = None;
            guard.machine.set_paused(true)?;
            // Drop the hardware input stream immediately to extinguish the macOS orange mic dot.
            guard.active_stream = None;
        } else {
            if !guard.machine.wake_word_available() {
                return Err(AudioError::Capture(
                    "Wake Word models are unavailable; use Push-to-Talk".to_string(),
                ));
            }
            if guard.active_stream.is_none() {
                guard.active_stream = Some(Self::open_audio_stream(&*self.adapter)?);
            }
            guard.machine.set_paused(false)?;
        }
        Ok(())
    }

    pub fn begin_push_to_talk(&self) -> Result<(), AudioError> {
        let events = {
            let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
            guard.follow_up_deadline = None;
            guard.confirmation_deadline = None;
            if guard.active_stream.is_none() {
                guard.active_stream = Some(Self::open_audio_stream(&*self.adapter)?);
            }
            guard.machine.begin_push_to_talk()
        };
        for ev in events {
            (self.on_event)(ev);
        }
        Ok(())
    }

    pub fn end_push_to_talk(&self) -> Result<(), AudioError> {
        let mut scratch = vec![0.0f32; 4096];
        let events = {
            let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
            let mut events = Self::drain_stream_locked(&mut guard, &mut scratch)?;
            events.extend(guard.machine.end_push_to_talk());
            if guard.machine.is_paused() {
                // Release temporary Push-to-Talk microphone stream immediately when returning to Paused.
                guard.active_stream = None;
            }
            events
        };
        for ev in events {
            (self.on_event)(ev);
        }
        Ok(())
    }

    pub fn abort_active_capture(&self) {
        if let Ok(mut guard) = self.shared.lock() {
            guard.follow_up_deadline = None;
            guard.confirmation_deadline = None;
            guard.machine.abort_active_capture();
            if guard.machine.is_paused() {
                guard.active_stream = None;
            }
        }
    }

    pub fn begin_follow_up_window(&self) -> Result<(), AudioError> {
        let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
        guard.confirmation_deadline = None;
        guard.machine.begin_follow_up_window()?;
        guard.follow_up_deadline = Some(Instant::now() + guard.machine.follow_up_duration());
        Ok(())
    }

    pub fn begin_confirmation_window(&self, duration: Duration) -> Result<(), AudioError> {
        let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
        if guard.active_stream.is_none() {
            guard.active_stream = Some(Self::open_audio_stream(&*self.adapter)?);
        }
        guard.follow_up_deadline = None;
        guard.machine.begin_confirmation_window(duration);
        guard.confirmation_deadline = Some(Instant::now() + duration);
        Ok(())
    }

    pub fn ensure_confirmation_window(&self, duration: Duration) -> Result<(), AudioError> {
        let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
        if guard.machine.mode() == StandbyListeningMode::FollowUpWindow
            && guard.machine.confirmation_silence_frames_remaining.is_some()
        {
            if guard.active_stream.is_none() {
                guard.active_stream = Some(Self::open_audio_stream(&*self.adapter)?);
            }
            guard.confirmation_deadline = Some(Instant::now() + duration);
            return Ok(());
        }
        drop(guard);
        self.begin_confirmation_window(duration)
    }
}

impl crate::host::AudioCaptureController for StandbyAudioRuntime {
    fn set_paused(&self, paused: bool) -> Result<(), AudioError> {
        StandbyAudioRuntime::set_paused(self, paused)
    }

    fn abort_capture(&self) {
        StandbyAudioRuntime::abort_active_capture(self);
    }

    fn begin_follow_up_window(&self) -> Result<(), AudioError> {
        StandbyAudioRuntime::begin_follow_up_window(self)
    }

    fn begin_confirmation_window(&self, duration: Duration) -> Result<(), AudioError> {
        StandbyAudioRuntime::begin_confirmation_window(self, duration)
    }

    fn ensure_confirmation_window(&self, duration: Duration) -> Result<(), AudioError> {
        StandbyAudioRuntime::ensure_confirmation_window(self, duration)
    }
}

impl Drop for StandbyAudioRuntime {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.shared.lock() {
            guard.active_stream = None;
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::FakeAudioInputAdapter;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct EnergyVad {
        calls: Arc<AtomicUsize>,
        threshold: f32,
    }

    impl VadDetector for EnergyVad {
        fn speech_probability(&mut self, samples_512: &[f32]) -> Result<f32, AudioError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let peak = samples_512.iter().copied().fold(0.0f32, |a, b| a.max(b.abs()));
            Ok(if peak >= self.threshold { 0.95 } else { 0.05 })
        }

        fn reset(&mut self) {}
    }

    struct CountingWakeWord {
        calls: Arc<AtomicUsize>,
        seen_samples: Arc<Mutex<Vec<f32>>>,
        trigger_after_calls: usize,
    }

    impl WakeWordDetector for CountingWakeWord {
        fn process_chunk_1280(&mut self, samples_1280: &[f32]) -> Result<f32, AudioError> {
            let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.seen_samples
                .lock()
                .unwrap()
                .extend_from_slice(samples_1280);
            if count >= self.trigger_after_calls {
                Ok(0.92)
            } else {
                Ok(0.05)
            }
        }

        fn reset(&mut self) {}
    }

    #[test]
    fn standby_gates_openwakeword_behind_vad_replays_preroll_and_captures_until_eos() {
        let vad_calls = Arc::new(AtomicUsize::new(0));
        let oww_calls = Arc::new(AtomicUsize::new(0));
        let oww_seen = Arc::new(Mutex::new(Vec::new()));

        let config = StandbyAudioConfig {
            pre_roll_samples: 2_560, // 2 OWW chunks in test
            command_onset_padding_samples: 512,
            vad_hangover_frames: 2,
            end_of_speech_silence_frames: 4,
            min_command_samples: 512,
            ..Default::default()
        };

        let mut machine = StandbyAudioMachine::new(
            config,
            Box::new(EnergyVad {
                calls: vad_calls.clone(),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: oww_calls.clone(),
                seen_samples: oww_seen.clone(),
                trigger_after_calls: 2,
            }),
        );

        // 1. Silence: VAD runs, OpenWakeWord stays at 0 inferences
        let silence = vec![0.0f32; 2_560];
        let events = machine.push_16khz_samples(&silence).expect("silence");
        assert!(events.is_empty());
        assert!(vad_calls.load(Ordering::SeqCst) > 0);
        assert_eq!(oww_calls.load(Ordering::SeqCst), 0);
        assert_eq!(machine.pre_roll_len(), 2_560);

        // 2. Speech onset -> replays pre-roll + live audio into OpenWakeWord, fires WakeWordDetected
        let speech = vec![0.5f32; 2_560];
        let events = machine.push_16khz_samples(&speech).expect("wake speech");
        assert!(oww_calls.load(Ordering::SeqCst) >= 2);
        {
            let seen = oww_seen.lock().unwrap();
            assert_eq!(seen[0], 0.0, "pre-roll silence must precede speech onset");
            assert_eq!(seen[seen.len() - 1], 0.5, "speech onset must follow pre-roll");
        }
        assert!(
            events
                .iter()
                .any(|e| matches!(e, StandbyAudioEvent::WakeWordDetected { .. })),
            "expected WakeWordDetected, got {events:?}"
        );
        assert_eq!(machine.mode(), StandbyListeningMode::CapturingWakeCommand);

        // 2.5 Brief pause shorter than EOS silence threshold must NOT end capture
        let brief_pause = vec![0.0f32; 1_536];
        assert!(machine
            .push_16khz_samples(&brief_pause)
            .expect("brief pause")
            .is_empty());
        assert_eq!(machine.mode(), StandbyListeningMode::CapturingWakeCommand);

        // 3. Spoken command followed by VAD silence triggers CommandCaptured
        let cmd_audio = vec![0.4f32; 2_048];
        let mid_events = machine.push_16khz_samples(&cmd_audio).expect("cmd audio");
        assert!(mid_events.is_empty());

        let eos_silence = vec![0.0f32; 2_048];
        let eos_events = machine.push_16khz_samples(&eos_silence).expect("eos silence");
        assert_eq!(machine.mode(), StandbyListeningMode::Standby);
        assert!(
            eos_events.iter().any(|e| matches!(
                e,
                StandbyAudioEvent::CommandCaptured {
                    trigger: CommandTrigger::WakeWord,
                    buffer,
                } if buffer.voiceprint_score == 0.0
            )),
            "expected CommandCaptured(WakeWord) with unverified score 0.0, got {eos_events:?}"
        );
    }

    #[test]
    fn wake_word_with_no_follow_up_speech_times_out_and_discards() {
        let mut machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                pre_roll_samples: 2_560,
                command_onset_padding_samples: 512,
                end_of_speech_silence_frames: 2,
                no_speech_timeout_frames: 4,
                min_command_samples: 256,
                ..Default::default()
            },
            Box::new(EnergyVad {
                calls: Arc::new(AtomicUsize::new(0)),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: Arc::new(AtomicUsize::new(0)),
                seen_samples: Arc::new(Mutex::new(Vec::new())),
                trigger_after_calls: 1,
            }),
        );

        let wake = machine.push_16khz_samples(&vec![0.5f32; 1_536]).expect("wake");
        assert!(wake
            .iter()
            .any(|e| matches!(e, StandbyAudioEvent::WakeWordDetected { .. })));

        // Pure silence past no_speech_timeout_frames -> discards without sending tail to STT
        let silence = machine
            .push_16khz_samples(&vec![0.0f32; 2_560])
            .expect("silence timeout");
        assert!(silence.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CaptureDiscarded {
                trigger: CommandTrigger::WakeWord,
                reason: DiscardReason::NoSpeechTimeout,
            }
        )));
        assert_eq!(machine.mode(), StandbyListeningMode::Standby);
    }

    #[test]
    fn paused_runtime_releases_mic_stream_and_allows_push_to_talk_capture() {
        let adapter = Arc::new(FakeAudioInputAdapter::new());

        let machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                min_command_samples: 512,
                ..Default::default()
            },
            Box::new(EnergyVad {
                calls: Arc::new(AtomicUsize::new(0)),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: Arc::new(AtomicUsize::new(0)),
                seen_samples: Arc::new(Mutex::new(Vec::new())),
                trigger_after_calls: 99,
            }),
        );

        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_cb = captured.clone();
        let runtime = StandbyAudioRuntime::start(
            adapter.clone(),
            machine,
            move |ev| {
                captured_cb.lock().unwrap().push(ev);
            },
        )
        .expect("start standby runtime");

        assert_eq!(adapter.active_streams(), 1);

        // Pausing tears down mic stream completely
        runtime.set_paused(true).expect("pause runtime");
        assert_eq!(adapter.active_streams(), 0);

        // Push-to-Talk while paused temporarily opens stream, captures, then releases mic again
        runtime.begin_push_to_talk().expect("begin PTT while paused");
        assert_eq!(adapter.active_streams(), 1);
        adapter.push_samples(&vec![0.25f32; 1_024]);
        runtime.end_push_to_talk().expect("end PTT while paused");
        assert_eq!(adapter.active_streams(), 0);

        let events = captured.lock().unwrap().clone();
        assert!(events.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CommandCaptured {
                trigger: CommandTrigger::PushToTalk,
                buffer,
            } if buffer.voiceprint_score == 1.0
        )));

        // Resuming from Paused reopens the continuous Standby microphone stream
        runtime.set_paused(false).expect("resume standby");
        assert_eq!(adapter.active_streams(), 1);
    }

    #[test]
    fn runtime_refuses_resume_when_wake_word_models_unavailable() {
        let adapter = Arc::new(FakeAudioInputAdapter::new());
        let machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                wake_word_available: false,
                min_command_samples: 512,
                ..Default::default()
            },
            Box::new(super::super::vad::NoopVadDetector),
            Box::new(super::super::wakeword::NoopWakeWordDetector),
        );

        let runtime = StandbyAudioRuntime::start(adapter.clone(), machine, |_| {})
            .expect("start PTT-only runtime");
        assert_eq!(adapter.active_streams(), 0);

        let err = runtime
            .set_paused(false)
            .expect_err("cannot resume Standby without Wake Word models");
        assert!(matches!(err, AudioError::Capture(_)));
        assert_eq!(adapter.active_streams(), 0);
    }

    #[test]
    fn failed_resume_keeps_machine_paused_so_subsequent_ptt_releases_mic() {
        use super::super::capture::{AudioInputFormat, AudioSampleSink};

        struct FlakyAudioAdapter {
            fail_next_open: AtomicBool,
            inner: FakeAudioInputAdapter,
        }

        impl AudioInputAdapter for FlakyAudioAdapter {
            fn open_input_stream(
                &self,
                on_interleaved_f32: AudioSampleSink,
            ) -> Result<(AudioInputFormat, Box<dyn AudioInputStream>), AudioError> {
                if self.fail_next_open.load(Ordering::SeqCst) {
                    return Err(AudioError::Capture("device unavailable".to_string()));
                }
                self.inner.open_input_stream(on_interleaved_f32)
            }
        }

        let adapter = Arc::new(FlakyAudioAdapter {
            fail_next_open: AtomicBool::new(false),
            inner: FakeAudioInputAdapter::new(),
        });

        let machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                min_command_samples: 512,
                ..Default::default()
            },
            Box::new(EnergyVad {
                calls: Arc::new(AtomicUsize::new(0)),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: Arc::new(AtomicUsize::new(0)),
                seen_samples: Arc::new(Mutex::new(Vec::new())),
                trigger_after_calls: 99,
            }),
        );

        let runtime = StandbyAudioRuntime::start(adapter.clone(), machine, |_| {})
            .expect("start standby runtime");
        runtime.set_paused(true).expect("pause succeeds");
        assert_eq!(adapter.inner.active_streams(), 0);

        // Resume fails while mic is unavailable -> machine MUST remain Paused
        adapter.fail_next_open.store(true, Ordering::SeqCst);
        assert!(runtime.set_paused(false).is_err());

        // Subsequent PTT works once mic returns and MUST immediately release stream on release
        adapter.fail_next_open.store(false, Ordering::SeqCst);
        runtime.begin_push_to_talk().expect("PTT start");
        assert_eq!(adapter.inner.active_streams(), 1);
        adapter.inner.push_samples(&vec![0.3f32; 1_024]);
        runtime.end_push_to_talk().expect("PTT release");
        assert_eq!(
            adapter.inner.active_streams(),
            0,
            "PTT release after failed resume must still release microphone"
        );
    }

    #[test]
    fn follow_up_window_captures_command_without_wake_word_and_expires_after_timeout() {
        let vad_calls = Arc::new(AtomicUsize::new(0));
        let wake_calls = Arc::new(AtomicUsize::new(0));
        let mut machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                vad_threshold: 0.2,
                command_onset_padding_samples: 512,
                follow_up_window_frames: 4,
                end_of_speech_silence_frames: 2,
                min_command_samples: 512,
                ..Default::default()
            },
            Box::new(EnergyVad {
                calls: vad_calls.clone(),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: wake_calls.clone(),
                seen_samples: Arc::new(Mutex::new(Vec::new())),
                trigger_after_calls: 1,
            }),
        );

        // Paused rejects opening a Follow-up Window
        machine.set_paused(true).expect("pause");
        assert!(machine.begin_follow_up_window().is_err());
        machine.set_paused(false).expect("resume standby");

        // 1. Open Follow-up Window -> silence expires after 4 frames without invoking WakeWord
        machine.begin_follow_up_window().expect("open follow-up");
        assert_eq!(machine.mode(), StandbyListeningMode::FollowUpWindow);
        let mut expired = false;
        for _ in 0..4 {
            let evs = machine.push_16khz_samples(&vec![0.0f32; 512]).unwrap();
            if evs.iter().any(|e| matches!(e, StandbyAudioEvent::FollowUpExpired)) {
                expired = true;
            }
        }
        assert!(expired, "silence must expire Follow-up Window back to Standby");
        assert_eq!(machine.mode(), StandbyListeningMode::Standby);
        assert_eq!(wake_calls.load(Ordering::SeqCst), 0);

        // 2. Re-open Follow-up Window -> speech captures Command without repeating Wake Word
        machine.begin_follow_up_window().expect("re-open follow-up");
        let mut events = Vec::new();
        events.extend(machine.push_16khz_samples(&vec![0.5f32; 1_024]).unwrap());
        events.extend(machine.push_16khz_samples(&vec![0.0f32; 1_024]).unwrap());
        assert_eq!(wake_calls.load(Ordering::SeqCst), 0);
        assert!(events.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CommandCaptured {
                trigger: CommandTrigger::FollowUp,
                ..
            }
        )));
        assert_eq!(machine.mode(), StandbyListeningMode::Standby);
    }

    #[test]
    fn standby_runtime_follow_up_window_expires_on_wall_clock_timer() {
        let adapter = Arc::new(FakeAudioInputAdapter::new());
        let machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                follow_up_duration: Duration::from_millis(60),
                ..Default::default()
            },
            Box::new(EnergyVad {
                calls: Arc::new(AtomicUsize::new(0)),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: Arc::new(AtomicUsize::new(0)),
                seen_samples: Arc::new(Mutex::new(Vec::new())),
                trigger_after_calls: 99,
            }),
        );

        let (tx, rx) = std::sync::mpsc::channel();
        let runtime = StandbyAudioRuntime::start(adapter, machine, move |ev| {
            let _ = tx.send(ev);
        })
        .expect("start runtime");

        runtime.begin_follow_up_window().expect("begin follow-up");
        let ev = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("follow-up timer expiry");
        assert_eq!(ev, StandbyAudioEvent::FollowUpExpired);
    }

    #[test]
    fn confirmation_window_remains_active_for_retries_across_phrases_and_full_duration() {
        let wake_calls = Arc::new(AtomicUsize::new(0));
        let mut machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                vad_threshold: 0.2,
                command_onset_padding_samples: 512,
                follow_up_window_frames: 2, // ~64ms: much shorter than confirmation window
                end_of_speech_silence_frames: 2,
                min_command_samples: 2_560,
                ..Default::default()
            },
            Box::new(EnergyVad {
                calls: Arc::new(AtomicUsize::new(0)),
                threshold: 0.2,
            }),
            Box::new(CountingWakeWord {
                calls: wake_calls.clone(),
                seen_samples: Arc::new(Mutex::new(Vec::new())),
                trigger_after_calls: 1,
            }),
        );

        // Even while Paused, confirmation window opens FollowUpWindow
        machine.set_paused(true).expect("pause");
        machine.begin_confirmation_window(Duration::from_millis(320)); // 10 frames
        assert_eq!(machine.mode(), StandbyListeningMode::FollowUpWindow);

        // Silence past normal follow_up_window_frames (2 frames) must NOT expire confirmation window
        let evs = machine.push_16khz_samples(&vec![0.0f32; 512 * 3]).unwrap();
        assert!(!evs
            .iter()
            .any(|e| matches!(e, StandbyAudioEvent::FollowUpExpired)));
        assert_eq!(machine.mode(), StandbyListeningMode::FollowUpWindow);

        // Short cough (TooShort -> CaptureDiscarded) must NOT drop out of confirmation window
        let mut cough_evs = Vec::new();
        cough_evs.extend(machine.push_16khz_samples(&vec![0.5f32; 512]).unwrap());
        cough_evs.extend(machine.push_16khz_samples(&vec![0.0f32; 1_024]).unwrap());
        assert!(cough_evs.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CaptureDiscarded {
                reason: DiscardReason::TooShort,
                ..
            }
        )));
        assert_eq!(machine.mode(), StandbyListeningMode::FollowUpWindow);

        // Attempt 1 (e.g. ambiguous speech) -> CommandCaptured, stays in FollowUpWindow for retry!
        let mut attempt1 = Vec::new();
        attempt1.extend(machine.push_16khz_samples(&vec![0.5f32; 1_536]).unwrap());
        attempt1.extend(machine.push_16khz_samples(&vec![0.0f32; 1_024]).unwrap());
        assert!(attempt1.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CommandCaptured {
                trigger: CommandTrigger::FollowUp,
                ..
            }
        )));
        assert_eq!(
            machine.mode(),
            StandbyListeningMode::FollowUpWindow,
            "confirmation window must stay active for retries after first spoken phrase"
        );

        // Attempt 2 (retry without wake word) -> CommandCaptured again!
        let mut attempt2 = Vec::new();
        attempt2.extend(machine.push_16khz_samples(&vec![0.5f32; 1_536]).unwrap());
        attempt2.extend(machine.push_16khz_samples(&vec![0.0f32; 1_024]).unwrap());
        assert!(attempt2.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CommandCaptured {
                trigger: CommandTrigger::FollowUp,
                ..
            }
        )));
        assert_eq!(wake_calls.load(Ordering::SeqCst), 0);

        // Explicit abort ends confirmation window and returns to Paused
        machine.abort_active_capture();
        assert_eq!(machine.mode(), StandbyListeningMode::Paused);
    }
}
