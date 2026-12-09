pub mod capture;
pub mod fbank;
pub mod mel;
pub mod ort_support;
pub mod preroll;
pub mod standby;
pub mod vad;
pub mod voiceprint;
pub mod wakeword;

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const COMMAND_SAMPLE_RATE_HZ: u32 = 16_000;
pub const COMMAND_CHANNELS: u8 = 1;

static TEMP_CLIP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    EmptyBuffer,
    InvalidPcm(String),
    InvalidWav(String),
    Playback(String),
    Capture(String),
    Resample(String),
    Onnx(String),
    LicenseViolation(String),
    LockPoisoned,
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBuffer => write!(f, "audio buffer cannot be empty"),
            Self::InvalidPcm(msg) => write!(f, "invalid PCM audio buffer: {msg}"),
            Self::InvalidWav(msg) => write!(f, "invalid WAV audio payload: {msg}"),
            Self::Playback(msg) => write!(f, "audio playback failed: {msg}"),
            Self::Capture(msg) => write!(f, "audio capture failed: {msg}"),
            Self::Resample(msg) => write!(f, "audio resampling failed: {msg}"),
            Self::Onnx(msg) => write!(f, "ONNX audio inference failed: {msg}"),
            Self::LicenseViolation(msg) => write!(f, "disallowed model license: {msg}"),
            Self::LockPoisoned => write!(f, "audio lock poisoned"),
        }
    }
}

impl std::error::Error for AudioError {}

impl From<AudioError> for String {
    fn from(err: AudioError) -> Self {
        err.to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PostVadAudioBuffer {
    pub pcm_s16le: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u8,
    pub voiceprint_score: f32,
}

impl PostVadAudioBuffer {
    pub fn from_i16_mono_16khz(samples: &[i16], voiceprint_score: f32) -> Result<Self, AudioError> {
        if samples.is_empty() {
            return Err(AudioError::EmptyBuffer);
        }
        let mut pcm_s16le = Vec::with_capacity(samples.len() * 2);
        for &sample in samples {
            pcm_s16le.extend_from_slice(&sample.to_le_bytes());
        }
        Self::from_pcm16_bytes(pcm_s16le, COMMAND_SAMPLE_RATE_HZ, COMMAND_CHANNELS, voiceprint_score)
    }

    pub fn from_pcm16_bytes(
        pcm_s16le: Vec<u8>,
        sample_rate: u32,
        channels: u8,
        voiceprint_score: f32,
    ) -> Result<Self, AudioError> {
        if pcm_s16le.is_empty() {
            return Err(AudioError::EmptyBuffer);
        }
        if !pcm_s16le.len().is_multiple_of(2) {
            return Err(AudioError::InvalidPcm(
                "PCM16 buffer byte length must be even".to_string(),
            ));
        }
        if sample_rate != COMMAND_SAMPLE_RATE_HZ || channels != COMMAND_CHANNELS {
            return Err(AudioError::InvalidPcm(format!(
                "expected {} Hz mono audio, got {sample_rate} Hz / {channels} ch",
                COMMAND_SAMPLE_RATE_HZ
            )));
        }
        if !voiceprint_score.is_finite() {
            return Err(AudioError::InvalidPcm(
                "voiceprint_score must be finite".to_string(),
            ));
        }
        Ok(Self {
            pcm_s16le,
            sample_rate,
            channels,
            voiceprint_score,
        })
    }

    pub fn to_i16_samples(&self) -> Result<Vec<i16>, AudioError> {
        pcm_s16le_to_i16(&self.pcm_s16le)
    }
}

pub fn pcm_s16le_to_i16(bytes: &[u8]) -> Result<Vec<i16>, AudioError> {
    if bytes.is_empty() {
        return Err(AudioError::EmptyBuffer);
    }
    if !bytes.len().is_multiple_of(2) {
        return Err(AudioError::InvalidPcm(
            "PCM16 buffer byte length must be even".to_string(),
        ));
    }
    let (chunks, _) = bytes.as_chunks::<2>();
    Ok(chunks
        .iter()
        .map(|chunk| i16::from_le_bytes(*chunk))
        .collect())
}

pub fn validate_wav_bytes(wav_bytes: &[u8]) -> Result<(), AudioError> {
    if wav_bytes.len() < 44 {
        return Err(AudioError::InvalidWav(
            "WAV header shorter than 44 bytes".to_string(),
        ));
    }
    if &wav_bytes[0..4] != b"RIFF" || &wav_bytes[8..12] != b"WAVE" {
        return Err(AudioError::InvalidWav(
            "missing RIFF/WAVE magic header".to_string(),
        ));
    }
    Ok(())
}

pub trait AudioOutputAdapter: Send + Sync {
    fn play_wav(&self, wav_bytes: &[u8]) -> Result<(), AudioError>;
    fn stop(&self) -> Result<(), AudioError>;
}

#[derive(Default)]
pub struct NoopAudioOutputAdapter;

impl AudioOutputAdapter for NoopAudioOutputAdapter {
    fn play_wav(&self, wav_bytes: &[u8]) -> Result<(), AudioError> {
        validate_wav_bytes(wav_bytes)
    }

    fn stop(&self) -> Result<(), AudioError> {
        Ok(())
    }
}

struct TempWavGuard {
    path: PathBuf,
}

impl TempWavGuard {
    fn create(wav_bytes: &[u8]) -> Result<Self, AudioError> {
        let seq = TEMP_CLIP_SEQ.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "ultron-reply-{}-{seq}.wav",
            std::process::id()
        ));
        fs::write(&path, wav_bytes).map_err(|e| AudioError::Playback(e.to_string()))?;
        Ok(Self { path })
    }
}

impl Drop for TempWavGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub struct MacOsAudioOutputAdapter {
    player_bin: PathBuf,
    active_child: Mutex<Option<Child>>,
    stop_epoch: AtomicU64,
}

impl MacOsAudioOutputAdapter {
    pub fn new() -> Self {
        Self::with_player_bin(PathBuf::from("/usr/bin/afplay"))
    }

    pub fn with_player_bin(player_bin: PathBuf) -> Self {
        Self {
            player_bin,
            active_child: Mutex::new(None),
            stop_epoch: AtomicU64::new(0),
        }
    }

    fn kill_active_child(&self) -> Result<(), AudioError> {
        let mut guard = self
            .active_child
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?;
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        Ok(())
    }
}

impl Default for MacOsAudioOutputAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioOutputAdapter for MacOsAudioOutputAdapter {
    fn play_wav(&self, wav_bytes: &[u8]) -> Result<(), AudioError> {
        validate_wav_bytes(wav_bytes)?;
        let start_epoch = self.stop_epoch.load(Ordering::SeqCst);
        self.kill_active_child()?;

        let clip = TempWavGuard::create(wav_bytes)?;
        let mut child = Command::new(&self.player_bin)
            .arg(&clip.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| AudioError::Playback(e.to_string()))?;

        {
            let mut guard = self
                .active_child
                .lock()
                .map_err(|_| AudioError::LockPoisoned)?;
            if self.stop_epoch.load(Ordering::SeqCst) != start_epoch {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(());
            }
            *guard = Some(child);
        }

        loop {
            let status_opt = {
                let mut guard = self
                    .active_child
                    .lock()
                    .map_err(|_| AudioError::LockPoisoned)?;
                let Some(child) = guard.as_mut() else {
                    return Ok(());
                };
                match child.try_wait() {
                    Ok(Some(status)) => {
                        *guard = None;
                        Some(status)
                    }
                    Ok(None) => None,
                    Err(err) => {
                        *guard = None;
                        return Err(AudioError::Playback(err.to_string()));
                    }
                }
            };

            if let Some(status) = status_opt {
                if self.stop_epoch.load(Ordering::SeqCst) != start_epoch || status.success() {
                    return Ok(());
                }
                return Err(AudioError::Playback(format!(
                    "audio player exited with status {status}"
                )));
            }

            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }

    fn stop(&self) -> Result<(), AudioError> {
        self.stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.kill_active_child()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::capture::{AudioInputAdapter, AudioInputFormat, AudioInputStream, AudioSampleSink};
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Condvar,
    };

    struct FakeInputStreamHandle {
        active_count: Arc<AtomicUsize>,
    }

    impl AudioInputStream for FakeInputStreamHandle {}

    impl Drop for FakeInputStreamHandle {
        fn drop(&mut self) {
            self.active_count.fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub(crate) struct FakeAudioInputAdapter {
        active_count: Arc<AtomicUsize>,
        sink: Mutex<Option<AudioSampleSink>>,
    }

    impl FakeAudioInputAdapter {
        pub(crate) fn new() -> Self {
            Self {
                active_count: Arc::new(AtomicUsize::new(0)),
                sink: Mutex::new(None),
            }
        }

        pub(crate) fn active_streams(&self) -> usize {
            self.active_count.load(Ordering::SeqCst)
        }

        pub(crate) fn push_samples(&self, samples: &[f32]) {
            if let Some(sink) = self.sink.lock().unwrap().as_mut() {
                sink(samples);
            }
        }
    }

    impl AudioInputAdapter for FakeAudioInputAdapter {
        fn open_input_stream(
            &self,
            on_interleaved_f32: AudioSampleSink,
        ) -> Result<(AudioInputFormat, Box<dyn AudioInputStream>), AudioError> {
            self.active_count.fetch_add(1, Ordering::SeqCst);
            *self.sink.lock().unwrap() = Some(on_interleaved_f32);
            Ok((
                AudioInputFormat {
                    sample_rate: COMMAND_SAMPLE_RATE_HZ,
                    channels: u16::from(COMMAND_CHANNELS),
                },
                Box::new(FakeInputStreamHandle {
                    active_count: self.active_count.clone(),
                }),
            ))
        }
    }

    pub(crate) struct RecordingAudioOutputAdapter {
        clips: Mutex<Vec<Vec<u8>>>,
        stop_calls: AtomicUsize,
        gate: Option<(Mutex<bool>, Condvar)>,
        started_signal: Option<(Mutex<bool>, Condvar)>,
    }

    impl RecordingAudioOutputAdapter {
        pub(crate) fn new() -> Self {
            Self {
                clips: Mutex::new(Vec::new()),
                stop_calls: AtomicUsize::new(0),
                gate: None,
                started_signal: None,
            }
        }

        pub(crate) fn blocking_until_stopped() -> Self {
            Self {
                clips: Mutex::new(Vec::new()),
                stop_calls: AtomicUsize::new(0),
                gate: Some((Mutex::new(false), Condvar::new())),
                started_signal: Some((Mutex::new(false), Condvar::new())),
            }
        }

        pub(crate) fn wait_until_playing(&self) {
            if let Some((lock, cvar)) = &self.started_signal {
                let mut started = lock.lock().unwrap();
                while !*started {
                    started = cvar.wait(started).unwrap();
                }
            }
        }

        pub(crate) fn recorded_clips(&self) -> Vec<Vec<u8>> {
            self.clips.lock().unwrap().clone()
        }

        pub(crate) fn stop_count(&self) -> usize {
            self.stop_calls.load(Ordering::SeqCst)
        }
    }

    impl AudioOutputAdapter for RecordingAudioOutputAdapter {
        fn play_wav(&self, wav_bytes: &[u8]) -> Result<(), AudioError> {
            validate_wav_bytes(wav_bytes)?;
            self.clips.lock().unwrap().push(wav_bytes.to_vec());
            if let Some((lock, cvar)) = &self.started_signal {
                let mut started = lock.lock().unwrap();
                *started = true;
                cvar.notify_all();
            }
            if let Some((lock, cvar)) = &self.gate {
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cvar.wait(released).unwrap();
                }
            }
            Ok(())
        }

        fn stop(&self) -> Result<(), AudioError> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            if let Some((lock, cvar)) = &self.gate {
                let mut released = lock.lock().unwrap();
                *released = true;
                cvar.notify_all();
            }
            Ok(())
        }
    }

    pub(crate) fn sample_wav_bytes() -> Vec<u8> {
        let mut wav = Vec::with_capacity(46);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&38u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&22_050u32.to_le_bytes());
        wav.extend_from_slice(&44_100u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&2u32.to_le_bytes());
        wav.extend_from_slice(&[0u8, 0u8]);
        wav
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_vad_buffer_validates_16khz_mono_pcm() {
        assert!(matches!(
            PostVadAudioBuffer::from_i16_mono_16khz(&[], 0.9),
            Err(AudioError::EmptyBuffer)
        ));
        assert!(matches!(
            PostVadAudioBuffer::from_pcm16_bytes(vec![1, 2, 3], 16_000, 1, 0.9),
            Err(AudioError::InvalidPcm(_))
        ));
        assert!(matches!(
            PostVadAudioBuffer::from_pcm16_bytes(vec![0, 1, 2, 3], 44_100, 1, 0.9),
            Err(AudioError::InvalidPcm(_))
        ));

        let valid = PostVadAudioBuffer::from_i16_mono_16khz(&[100, -100, 250], 0.87)
            .expect("valid 16kHz mono buffer");
        assert_eq!(valid.pcm_s16le.len(), 6);
        assert_eq!(valid.sample_rate, 16_000);
        assert_eq!(valid.channels, 1);
        assert!((valid.voiceprint_score - 0.87).abs() < f32::EPSILON);
    }

    #[test]
    fn wav_playback_rejects_corrupt_payload_and_records_valid_wav() {
        let adapter = test_support::RecordingAudioOutputAdapter::new();
        assert!(matches!(
            adapter.play_wav(b"not-a-wav"),
            Err(AudioError::InvalidWav(_))
        ));

        let wav = test_support::sample_wav_bytes();
        adapter.play_wav(&wav).expect("play valid wav");
        assert_eq!(adapter.recorded_clips(), vec![wav]);
        adapter.stop().expect("stop succeeds");
        assert_eq!(adapter.stop_count(), 1);
    }
}
