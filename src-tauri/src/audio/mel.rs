use super::preroll::clamp_unit_pcm;
use super::AudioError;
use realfft::{num_complex::Complex32, RealFftPlanner, RealToComplex};
use std::sync::Arc;

pub const OWW_CHUNK_SAMPLES: usize = 1280; // 80 ms @ 16 kHz
pub const OWW_OVERLAP_SAMPLES: usize = 480; // 30 ms @ 16 kHz
pub const OWW_FRAMES_PER_STEP: usize = 8;
pub const OWW_MEL_BINS: usize = 32;
pub const OWW_MEL_WINDOW_FRAMES: usize = 76;

const N_FFT: usize = 512;
const WIN_LENGTH: usize = 400;
const HOP_LENGTH: usize = 160;
const NUM_SPEC_BINS: usize = N_FFT / 2 + 1;
const SAMPLE_RATE_HZ: f32 = 16_000.0;
const MEL_F_MIN_HZ: f32 = 60.0;
const MEL_F_MAX_HZ: f32 = 3_800.0;

fn hz_to_slaney_mel(hz: f32) -> f32 {
    const F_SP: f32 = 200.0 / 3.0;
    const MIN_LOG_HZ: f32 = 1000.0;
    const MIN_LOG_MEL: f32 = MIN_LOG_HZ / F_SP;
    let log_step = 6.4_f32.ln() / 27.0;
    if hz >= MIN_LOG_HZ {
        MIN_LOG_MEL + (hz / MIN_LOG_HZ).ln() / log_step
    } else {
        hz / F_SP
    }
}

fn slaney_mel_to_hz(mel: f32) -> f32 {
    const F_SP: f32 = 200.0 / 3.0;
    const MIN_LOG_HZ: f32 = 1000.0;
    const MIN_LOG_MEL: f32 = MIN_LOG_HZ / F_SP;
    let log_step = 6.4_f32.ln() / 27.0;
    if mel >= MIN_LOG_MEL {
        MIN_LOG_HZ * (log_step * (mel - MIN_LOG_MEL)).exp()
    } else {
        F_SP * mel
    }
}

fn build_mel_filterbank() -> Vec<f32> {
    let mel_min = hz_to_slaney_mel(MEL_F_MIN_HZ);
    let mel_max = hz_to_slaney_mel(MEL_F_MAX_HZ);

    let mut mel_points = Vec::with_capacity(OWW_MEL_BINS + 2);
    for i in 0..(OWW_MEL_BINS + 2) {
        let frac = i as f32 / (OWW_MEL_BINS + 1) as f32;
        mel_points.push(slaney_mel_to_hz(mel_min + frac * (mel_max - mel_min)));
    }

    let mut fft_freqs = Vec::with_capacity(NUM_SPEC_BINS);
    for k in 0..NUM_SPEC_BINS {
        fft_freqs.push(k as f32 * SAMPLE_RATE_HZ / N_FFT as f32);
    }

    let mut fb = vec![0.0f32; OWW_MEL_BINS * NUM_SPEC_BINS];
    for m in 0..OWW_MEL_BINS {
        let f_left = mel_points[m];
        let f_center = mel_points[m + 1];
        let f_right = mel_points[m + 2];
        let slaney_norm = 2.0 / (f_right - f_left).max(1e-6);

        for (k, &freq) in fft_freqs.iter().enumerate() {
            let weight = if freq > f_left && freq <= f_center {
                (freq - f_left) / (f_center - f_left).max(1e-6)
            } else if freq > f_center && freq < f_right {
                (f_right - freq) / (f_right - f_center).max(1e-6)
            } else {
                0.0
            };
            fb[m * NUM_SPEC_BINS + k] = weight * slaney_norm;
        }
    }
    fb
}

fn build_hann_window() -> [f32; WIN_LENGTH] {
    let mut win = [0.0f32; WIN_LENGTH];
    for (i, w) in win.iter_mut().enumerate() {
        let phase = 2.0 * std::f32::consts::PI * (i as f32) / (WIN_LENGTH as f32);
        *w = 0.5 * (1.0 - phase.cos());
    }
    win
}

pub struct PureRustMelSpectrogram {
    overlap: [f32; OWW_OVERLAP_SAMPLES],
    rolling_mel: Vec<f32>,
    fft: Arc<dyn RealToComplex<f32>>,
    hann_window: [f32; WIN_LENGTH],
    mel_filterbank: Vec<f32>,
    combined_input: Vec<f32>,
    fft_in: Vec<f32>,
    fft_out: Vec<Complex32>,
    power_bins: Vec<f32>,
    new_frames: Vec<f32>,
}

impl PureRustMelSpectrogram {
    pub fn new() -> Result<Self, AudioError> {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(N_FFT);
        let fft_out = fft.make_output_vec();

        Ok(Self {
            overlap: [0.0; OWW_OVERLAP_SAMPLES],
            rolling_mel: vec![-8.0; OWW_MEL_WINDOW_FRAMES * OWW_MEL_BINS],
            fft,
            hann_window: build_hann_window(),
            mel_filterbank: build_mel_filterbank(),
            combined_input: Vec::with_capacity(OWW_OVERLAP_SAMPLES + OWW_CHUNK_SAMPLES),
            fft_in: vec![0.0; N_FFT],
            fft_out,
            power_bins: vec![0.0; NUM_SPEC_BINS],
            new_frames: vec![0.0; OWW_FRAMES_PER_STEP * OWW_MEL_BINS],
        })
    }

    pub fn reset(&mut self) {
        self.overlap.fill(0.0);
        self.rolling_mel.fill(-8.0);
    }

    /// Processes 1280 normalized 16 kHz samples (`[-1.0, 1.0]`), scales to OpenWakeWord's
    /// 16-bit PCM range (`[-32768.0, 32767.0]`), computes 32 Slaney log-mel bins over `60..3800 Hz`,
    /// applies OpenWakeWord's `db / 10.0 + 2.0` transform, and updates the rolling `76x32` buffer.
    pub fn push_normalized_1280(&mut self, samples: &[f32]) -> Result<&[f32], AudioError> {
        if samples.len() != OWW_CHUNK_SAMPLES {
            return Err(AudioError::InvalidPcm(format!(
                "expected {OWW_CHUNK_SAMPLES} samples for OpenWakeWord mel step, got {}",
                samples.len()
            )));
        }

        self.combined_input.clear();
        self.combined_input.extend_from_slice(&self.overlap);
        for &s in samples {
            self.combined_input.push(clamp_unit_pcm(s) * 32_767.0);
        }

        self.overlap
            .copy_from_slice(&self.combined_input[self.combined_input.len() - OWW_OVERLAP_SAMPLES..]);

        for frame_idx in 0..OWW_FRAMES_PER_STEP {
            let start = frame_idx * HOP_LENGTH;
            self.fft_in.fill(0.0);
            for (i, (&sample, &win)) in self.combined_input[start..start + WIN_LENGTH]
                .iter()
                .zip(self.hann_window.iter())
                .enumerate()
            {
                self.fft_in[i] = sample * win;
            }

            self.fft
                .process(&mut self.fft_in, &mut self.fft_out)
                .map_err(|e| AudioError::Onnx(format!("pure-Rust STFT failed: {e}")))?;

            for (dst, bin) in self.power_bins.iter_mut().zip(self.fft_out.iter()) {
                *dst = bin.re * bin.re + bin.im * bin.im;
            }

            let frame_dst =
                &mut self.new_frames[frame_idx * OWW_MEL_BINS..(frame_idx + 1) * OWW_MEL_BINS];
            for (m, out_val) in frame_dst.iter_mut().enumerate() {
                let row = &self.mel_filterbank[m * NUM_SPEC_BINS..(m + 1) * NUM_SPEC_BINS];
                let mel_energy: f32 = row
                    .iter()
                    .zip(self.power_bins.iter())
                    .map(|(&w, &p)| w * p)
                    .sum();
                let db = 10.0 * mel_energy.max(1e-10).log10();
                // OpenWakeWord melspec_transform: spec_db / 10.0 + 2.0
                *out_val = db / 10.0 + 2.0;
            }
        }

        let keep = (OWW_MEL_WINDOW_FRAMES - OWW_FRAMES_PER_STEP) * OWW_MEL_BINS;
        self.rolling_mel
            .copy_within(OWW_FRAMES_PER_STEP * OWW_MEL_BINS.., 0);
        self.rolling_mel[keep..].copy_from_slice(&self.new_frames);

        Ok(&self.rolling_mel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_chunk(freq_hz: f32, amp: f32) -> Vec<f32> {
        (0..OWW_CHUNK_SAMPLES)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                (2.0 * std::f32::consts::PI * freq_hz * t).sin() * amp
            })
            .collect()
    }

    #[test]
    fn pure_rust_mel_produces_76x32_openwakeword_features_with_energy_discrimination() {
        let mut mel = PureRustMelSpectrogram::new().expect("create mel extractor");

        // Silence produces OpenWakeWord's -8.0 baseline (10*log10(1e-10)/10 + 2.0 = -8.0)
        let silence = vec![0.0f32; OWW_CHUNK_SAMPLES];
        let silent_out = mel.push_normalized_1280(&silence).expect("silence chunk");
        assert_eq!(silent_out.len(), OWW_MEL_WINDOW_FRAMES * OWW_MEL_BINS);
        let silent_last_frame = silent_out[(OWW_MEL_WINDOW_FRAMES - 1) * OWW_MEL_BINS..].to_vec();
        assert!(
            silent_last_frame.iter().all(|&v| (v - (-8.0)).abs() < 1e-4),
            "expected -8.0 OpenWakeWord silence floor, got {silent_last_frame:?}"
        );

        // 1 kHz tone (inside 60..=3800 Hz Slaney band) raises middle mel bins significantly
        let tone_1k = sine_chunk(1_000.0, 0.25);
        let tone_out = mel.push_normalized_1280(&tone_1k).expect("1kHz chunk");
        assert_eq!(tone_out.len(), OWW_MEL_WINDOW_FRAMES * OWW_MEL_BINS);
        let tone_last_frame = &tone_out[(OWW_MEL_WINDOW_FRAMES - 1) * OWW_MEL_BINS..];

        let silent_max = silent_last_frame
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let tone_max = tone_last_frame
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            tone_max > silent_max + 8.0,
            "1 kHz tone peak ({tone_max}) should far exceed silence ({silent_max})"
        );
        assert!(tone_out.iter().all(|v| v.is_finite()));

        // 6 kHz tone (above 3800 Hz cutoff) stays muted compared to 1 kHz
        mel.reset();
        let tone_6k = sine_chunk(6_000.0, 0.25);
        let high_out = mel.push_normalized_1280(&tone_6k).expect("6kHz chunk");
        let high_last_frame = &high_out[(OWW_MEL_WINDOW_FRAMES - 1) * OWW_MEL_BINS..];
        let high_max = high_last_frame
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            tone_max > high_max + 5.0,
            "in-band 1 kHz ({tone_max}) should exceed out-of-band 6 kHz ({high_max})"
        );

        // Rejects wrong chunk size
        assert!(mel.push_normalized_1280(&[0.0; 100]).is_err());
    }
}
