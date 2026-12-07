use super::capture::{AudioInputAdapter, AudioInputStream, MonoResampler16k};
use super::mel::OWW_CHUNK_SAMPLES;
use super::onnx::{VadDetector, WakeWordDetector, VAD_FRAME_SAMPLES};
use super::preroll::{f32_to_i16_pcm, PreRollRingBuffer, DEFAULT_PREROLL_SAMPLES};
use super::{AudioError, PostVadAudioBuffer};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapRb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandTrigger {
    WakeWord,
    PushToTalk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandbyListeningMode {
    Standby,
    CapturingWakeCommand,
    CapturingPushToTalk,
    Paused,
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
    CaptureDiscardedTooShort {
        trigger: CommandTrigger,
    },
}

#[derive(Debug, Clone)]
pub struct StandbyAudioConfig {
    pub vad_threshold: f32,
    pub wake_word_threshold: f32,
    pub pre_roll_samples: usize,
    pub wake_command_preroll_samples: usize,
    pub vad_hangover_frames: usize,
    pub end_of_speech_silence_frames: usize,
    pub no_speech_timeout_frames: usize,
    pub min_command_samples: usize,
    pub max_command_samples: usize,
}

impl Default for StandbyAudioConfig {
    fn default() -> Self {
        Self {
            vad_threshold: 0.5,
            wake_word_threshold: 0.5,
            pre_roll_samples: DEFAULT_PREROLL_SAMPLES,
            wake_command_preroll_samples: 5_120, // 320 ms command-onset safety cushion
            vad_hangover_frames: 15,             // ~480 ms
            end_of_speech_silence_frames: 25,    // ~800 ms
            no_speech_timeout_frames: 125,       // ~4.0 s if no command follows wake word
            min_command_samples: 3_200,          // 200 ms
            max_command_samples: 15 * 16_000,    // 15 s
        }
    }
}

pub struct StandbyAudioMachine {
    config: StandbyAudioConfig,
    vad: Box<dyn VadDetector>,
    wake_word: Box<dyn WakeWordDetector>,
    mode: StandbyListeningMode,
    paused: bool,
    pre_roll: PreRollRingBuffer,
    vad_pending: Vec<f32>,
    wakeword_pending: Vec<f32>,
    vad_gate_active: bool,
    vad_hangover_remaining: usize,
    command_samples: Vec<f32>,
    speech_seen_in_command: bool,
    silence_frames_in_command: usize,
    frames_before_command_speech: usize,
}

impl StandbyAudioMachine {
    pub fn new(
        config: StandbyAudioConfig,
        vad: Box<dyn VadDetector>,
        wake_word: Box<dyn WakeWordDetector>,
    ) -> Self {
        let pre_roll = PreRollRingBuffer::new(config.pre_roll_samples);
        Self {
            config,
            vad,
            wake_word,
            mode: StandbyListeningMode::Standby,
            paused: false,
            pre_roll,
            vad_pending: Vec::with_capacity(VAD_FRAME_SAMPLES * 2),
            wakeword_pending: Vec::with_capacity(OWW_CHUNK_SAMPLES * 4),
            vad_gate_active: false,
            vad_hangover_remaining: 0,
            command_samples: Vec::new(),
            speech_seen_in_command: false,
            silence_frames_in_command: 0,
            frames_before_command_speech: 0,
        }
    }

    pub fn mode(&self) -> StandbyListeningMode {
        self.mode
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn pre_roll_len(&self) -> usize {
        self.pre_roll.len()
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.reset_detectors();
        self.mode = if paused {
            StandbyListeningMode::Paused
        } else {
            StandbyListeningMode::Standby
        };
    }

    pub fn begin_push_to_talk(&mut self) -> Vec<StandbyAudioEvent> {
        if self.mode == StandbyListeningMode::CapturingPushToTalk {
            return Vec::new();
        }
        self.reset_detectors();
        self.mode = StandbyListeningMode::CapturingPushToTalk;
        vec![StandbyAudioEvent::PushToTalkStarted]
    }

    pub fn end_push_to_talk(&mut self) -> Vec<StandbyAudioEvent> {
        if self.mode != StandbyListeningMode::CapturingPushToTalk {
            return Vec::new();
        }
        let event = self.finalize_command(CommandTrigger::PushToTalk);
        self.reset_detectors();
        self.mode = if self.paused {
            StandbyListeningMode::Paused
        } else {
            StandbyListeningMode::Standby
        };
        vec![event]
    }

    pub fn abort_active_capture(&mut self) {
        self.reset_detectors();
        self.mode = if self.paused {
            StandbyListeningMode::Paused
        } else {
            StandbyListeningMode::Standby
        };
    }

    pub fn push_16khz_samples(
        &mut self,
        samples: &[f32],
    ) -> Result<Vec<StandbyAudioEvent>, AudioError> {
        if samples.is_empty() || self.mode == StandbyListeningMode::Paused {
            return Ok(Vec::new());
        }

        if self.mode == StandbyListeningMode::CapturingPushToTalk {
            let remaining = self
                .config
                .max_command_samples
                .saturating_sub(self.command_samples.len());
            if remaining > 0 {
                let take = remaining.min(samples.len());
                self.command_samples.extend_from_slice(&samples[..take]);
            }
            return Ok(Vec::new());
        }

        let mut events = Vec::new();
        self.vad_pending.extend_from_slice(samples);

        while self.vad_pending.len() >= VAD_FRAME_SAMPLES {
            let frame: Vec<f32> = self.vad_pending.drain(..VAD_FRAME_SAMPLES).collect();
            match self.mode {
                StandbyListeningMode::Standby => {
                    self.process_standby_frame(&frame, &mut events)?;
                }
                StandbyListeningMode::CapturingWakeCommand => {
                    self.process_wake_command_frame(&frame, &mut events)?;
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
                self.command_samples.clear();
                if self.config.wake_command_preroll_samples > 0 {
                    // `pre_roll` already holds every frame up to this point in chronological order.
                    self.command_samples.extend(
                        self.pre_roll
                            .snapshot_tail(self.config.wake_command_preroll_samples),
                    );
                }
                self.wakeword_pending.clear();
                self.vad_gate_active = false;
                self.vad_hangover_remaining = 0;
                self.speech_seen_in_command = false;
                self.silence_frames_in_command = 0;
                self.frames_before_command_speech = 0;
                self.wake_word.reset();
                self.mode = StandbyListeningMode::CapturingWakeCommand;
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
        let remaining = self
            .config
            .max_command_samples
            .saturating_sub(self.command_samples.len());
        if remaining > 0 {
            let take = remaining.min(frame.len());
            self.command_samples.extend_from_slice(&frame[..take]);
        }

        let prob = self.vad.speech_probability(frame)?;
        if prob >= self.config.vad_threshold {
            self.speech_seen_in_command = true;
            self.silence_frames_in_command = 0;
        } else if self.speech_seen_in_command {
            self.silence_frames_in_command += 1;
        } else {
            self.frames_before_command_speech += 1;
        }

        let timed_out_waiting_for_command = !self.speech_seen_in_command
            && self.frames_before_command_speech >= self.config.no_speech_timeout_frames;
        let reached_max = self.command_samples.len() >= self.config.max_command_samples;
        let reached_eos = self.speech_seen_in_command
            && self.silence_frames_in_command >= self.config.end_of_speech_silence_frames;

        if timed_out_waiting_for_command {
            events.push(StandbyAudioEvent::CaptureDiscardedTooShort {
                trigger: CommandTrigger::WakeWord,
            });
            self.reset_detectors();
            self.mode = if self.paused {
                StandbyListeningMode::Paused
            } else {
                StandbyListeningMode::Standby
            };
        } else if reached_max || reached_eos {
            events.push(self.finalize_command(CommandTrigger::WakeWord));
            self.reset_detectors();
            self.mode = if self.paused {
                StandbyListeningMode::Paused
            } else {
                StandbyListeningMode::Standby
            };
        }

        Ok(())
    }

    fn finalize_command(&mut self, trigger: CommandTrigger) -> StandbyAudioEvent {
        let raw = std::mem::take(&mut self.command_samples);
        if raw.len() < self.config.min_command_samples {
            return StandbyAudioEvent::CaptureDiscardedTooShort { trigger };
        }
        let pcm_i16 = f32_to_i16_pcm(&raw);
        // Voiceprint score verification is introduced in #18; Push-to-Talk always bypasses it.
        match PostVadAudioBuffer::from_i16_mono_16khz(&pcm_i16, 1.0) {
            Ok(buffer) => StandbyAudioEvent::CommandCaptured { buffer, trigger },
            Err(_) => StandbyAudioEvent::CaptureDiscardedTooShort { trigger },
        }
    }

    fn reset_detectors(&mut self) {
        self.vad_pending.clear();
        self.wakeword_pending.clear();
        self.command_samples.clear();
        self.vad_gate_active = false;
        self.vad_hangover_remaining = 0;
        self.speech_seen_in_command = false;
        self.silence_frames_in_command = 0;
        self.frames_before_command_speech = 0;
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
                    Self::drain_stream_locked(&mut guard, &mut scratch)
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
        Ok(all_events)
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), AudioError> {
        let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
        if paused {
            // Drop the hardware input stream immediately to extinguish the macOS orange mic dot.
            guard.active_stream = None;
            guard.machine.set_paused(true);
        } else {
            guard.machine.set_paused(false);
            if guard.active_stream.is_none() {
                guard.active_stream = Some(Self::open_audio_stream(&*self.adapter)?);
            }
        }
        Ok(())
    }

    pub fn begin_push_to_talk(&self) -> Result<(), AudioError> {
        let events = {
            let mut guard = self.shared.lock().map_err(|_| AudioError::LockPoisoned)?;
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
            guard.machine.abort_active_capture();
            if guard.machine.is_paused() {
                guard.active_stream = None;
            }
        }
    }
}

impl crate::host::AudioCaptureController for StandbyAudioRuntime {
    fn set_paused(&self, paused: bool) -> Result<(), AudioError> {
        StandbyAudioRuntime::set_paused(self, paused)
    }

    fn abort_capture(&self) {
        StandbyAudioRuntime::abort_active_capture(self);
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
            wake_command_preroll_samples: 512,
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
        let brief_pause = vec![0.0f32; 1_536]; // 3 frames < end_of_speech_silence_frames (4)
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
                    ..
                }
            )),
            "expected CommandCaptured(WakeWord), got {eos_events:?}"
        );
    }

    #[test]
    fn wake_word_with_no_follow_up_speech_times_out_and_discards() {
        let mut machine = StandbyAudioMachine::new(
            StandbyAudioConfig {
                pre_roll_samples: 2_560,
                wake_command_preroll_samples: 512,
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
            StandbyAudioEvent::CaptureDiscardedTooShort {
                trigger: CommandTrigger::WakeWord
            }
        )));
        assert_eq!(machine.mode(), StandbyListeningMode::Standby);
    }

    #[test]
    fn paused_runtime_releases_mic_stream_and_allows_push_to_talk_capture() {
        struct FakeStream {
            active_count: Arc<AtomicUsize>,
        }
        impl AudioInputStream for FakeStream {}
        impl Drop for FakeStream {
            fn drop(&mut self) {
                self.active_count.fetch_sub(1, Ordering::SeqCst);
            }
        }

        struct FakeAudioAdapter {
            active_count: Arc<AtomicUsize>,
            open_count: Arc<AtomicUsize>,
            sink: Mutex<Option<super::super::capture::AudioSampleSink>>,
        }
        impl AudioInputAdapter for FakeAudioAdapter {
            fn open_input_stream(
                &self,
                on_interleaved_f32: super::super::capture::AudioSampleSink,
            ) -> Result<(super::super::capture::AudioInputFormat, Box<dyn AudioInputStream>), AudioError>
            {
                self.open_count.fetch_add(1, Ordering::SeqCst);
                self.active_count.fetch_add(1, Ordering::SeqCst);
                *self.sink.lock().unwrap() = Some(on_interleaved_f32);
                Ok((
                    super::super::capture::AudioInputFormat {
                        sample_rate: 16_000,
                        channels: 1,
                    },
                    Box::new(FakeStream {
                        active_count: self.active_count.clone(),
                    }),
                ))
            }
        }

        let active_count = Arc::new(AtomicUsize::new(0));
        let open_count = Arc::new(AtomicUsize::new(0));
        let adapter = Arc::new(FakeAudioAdapter {
            active_count: active_count.clone(),
            open_count: open_count.clone(),
            sink: Mutex::new(None),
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

        assert_eq!(active_count.load(Ordering::SeqCst), 1);

        // Pausing tears down mic stream completely
        runtime.set_paused(true).expect("pause runtime");
        assert_eq!(active_count.load(Ordering::SeqCst), 0);

        // Push-to-Talk while paused temporarily opens stream, captures, then releases mic again
        runtime.begin_push_to_talk().expect("begin PTT while paused");
        assert_eq!(active_count.load(Ordering::SeqCst), 1);
        {
            let mut guard = adapter.sink.lock().unwrap();
            let sink = guard.as_mut().expect("active PTT sink");
            sink(&vec![0.25f32; 1_024]);
        }
        runtime.end_push_to_talk().expect("end PTT while paused");
        assert_eq!(active_count.load(Ordering::SeqCst), 0);

        let events = captured.lock().unwrap().clone();
        assert!(events.iter().any(|e| matches!(
            e,
            StandbyAudioEvent::CommandCaptured {
                trigger: CommandTrigger::PushToTalk,
                ..
            }
        )));

        // Resuming from Paused reopens the continuous Standby microphone stream
        runtime.set_paused(false).expect("resume standby");
        assert_eq!(active_count.load(Ordering::SeqCst), 1);
    }
}
