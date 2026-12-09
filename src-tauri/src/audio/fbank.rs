use super::{AudioError, COMMAND_SAMPLE_RATE_HZ};
use kaldi_fbank::{FbankOptions, OnlineFbank, WindowType};

pub const WESPEAKER_FBANK_BINS: usize = 80;
pub const WESPEAKER_MIN_SAMPLES: usize = 400; // 25 ms @ 16 kHz (one full Hamming frame)

fn wespeaker_fbank_options() -> FbankOptions {
    let mut opts = FbankOptions::default();
    opts.frame_opts.samp_freq = COMMAND_SAMPLE_RATE_HZ as f32;
    opts.frame_opts.frame_length_ms = 25.0;
    opts.frame_opts.frame_shift_ms = 10.0;
    opts.frame_opts.dither = 0.0;
    opts.frame_opts.window_type = WindowType::Hamming;
    opts.frame_opts.preemph_coeff = 0.97;
    opts.frame_opts.remove_dc_offset = true;
    opts.frame_opts.round_to_power_of_two = true;
    opts.frame_opts.snip_edges = true;
    opts.frame_opts.center = false;
    opts.mel_opts.num_bins = WESPEAKER_FBANK_BINS as i32;
    opts.mel_opts.low_freq = 20.0;
    opts.mel_opts.high_freq = 0.0;
    opts.use_energy = false;
    opts.use_log_fbank = true;
    opts.use_power = true;
    opts
}

fn extract_from_scaled_pcm(scaled_samples: &[f32]) -> Result<(usize, Vec<f32>), AudioError> {
    if scaled_samples.len() < WESPEAKER_MIN_SAMPLES {
        return Err(AudioError::InvalidPcm(format!(
            "WeSpeaker fbank requires at least {WESPEAKER_MIN_SAMPLES} samples (25 ms), got {}",
            scaled_samples.len()
        )));
    }
    if scaled_samples.iter().any(|s| !s.is_finite()) {
        return Err(AudioError::InvalidPcm(
            "audio samples contain non-finite values".to_string(),
        ));
    }

    let mut fbank = OnlineFbank::new(wespeaker_fbank_options());
    fbank.accept_waveform(COMMAND_SAMPLE_RATE_HZ as f32, scaled_samples);
    fbank.input_finished();

    let num_frames = fbank.num_frames_ready() as usize;
    if num_frames == 0 {
        return Err(AudioError::InvalidPcm(
            "WeSpeaker fbank produced zero frames".to_string(),
        ));
    }

    let mut out = Vec::with_capacity(num_frames * WESPEAKER_FBANK_BINS);
    let mut bin_sums = [0.0f64; WESPEAKER_FBANK_BINS];
    for frame_idx in 0..num_frames {
        let frame = fbank.get_frame(frame_idx as i32);
        if frame.len() != WESPEAKER_FBANK_BINS {
            return Err(AudioError::InvalidPcm(format!(
                "expected {WESPEAKER_FBANK_BINS} fbank bins, got {}",
                frame.len()
            )));
        }
        for (bin, &val) in frame.iter().enumerate() {
            bin_sums[bin] += f64::from(val);
            out.push(val);
        }
    }

    // Per-utterance Cepstral Mean Normalization (CMN) across time axis T; no variance normalization.
    let inv_frames = 1.0 / (num_frames as f64);
    let means: [f32; WESPEAKER_FBANK_BINS] =
        std::array::from_fn(|bin| (bin_sums[bin] * inv_frames) as f32);
    let (frames, _) = out.as_chunks_mut::<WESPEAKER_FBANK_BINS>();
    for frame in frames {
        for (val, mean) in frame.iter_mut().zip(means.iter()) {
            *val -= *mean;
        }
    }

    Ok((num_frames, out))
}

/// Computes WeSpeaker CAM++ 80-bin Kaldi FBank + CMN features from 16 kHz mono `i16` PCM.
pub fn extract_wespeaker_fbank_from_i16(samples: &[i16]) -> Result<(usize, Vec<f32>), AudioError> {
    let scaled: Vec<f32> = samples.iter().map(|&s| f32::from(s)).collect();
    extract_from_scaled_pcm(&scaled)
}

/// Computes WeSpeaker CAM++ 80-bin Kaldi FBank + CMN features from normalized `[-1.0, 1.0]` 16 kHz PCM.
pub fn extract_wespeaker_fbank_from_f32(samples: &[f32]) -> Result<(usize, Vec<f32>), AudioError> {
    const SCALE_INT16: f32 = 32_768.0;
    let scaled: Vec<f32> = samples.iter().map(|&s| s * SCALE_INT16).collect();
    extract_from_scaled_pcm(&scaled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wespeaker_fbank_rejects_short_buffers_and_outputs_zero_mean_80_bins() {
        assert!(matches!(
            extract_wespeaker_fbank_from_i16(&[0; 399]),
            Err(AudioError::InvalidPcm(_))
        ));

        // 1 second of voiced-like multi-harmonic signal at 16 kHz
        let pcm: Vec<i16> = (0..16_000)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                let s = 0.4 * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
                    + 0.25 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                    + 0.15 * (2.0 * std::f32::consts::PI * 1100.0 * t).sin();
                (s * 16_000.0) as i16
            })
            .collect();

        let (frames, feats) =
            extract_wespeaker_fbank_from_i16(&pcm).expect("valid 1s fbank extraction");
        // Kaldi snip_edges=true on 16000 samples (400 len, 160 shift): 1 + (16000 - 400) / 160 = 98 frames
        assert_eq!(frames, 98);
        assert_eq!(feats.len(), frames * WESPEAKER_FBANK_BINS);

        // Per-utterance CMN: mean of each of the 80 bins across time must be ~0 (within fp tolerance)
        // and values are not all uniform zeros (unlike unit-variance normalization, std varies by bin).
        let mut max_abs = 0.0f32;
        for bin in 0..WESPEAKER_FBANK_BINS {
            let mean: f32 = (0..frames)
                .map(|t| feats[t * WESPEAKER_FBANK_BINS + bin])
                .sum::<f32>()
                / (frames as f32);
            assert!(
                mean.abs() < 1e-4,
                "CMN mean for bin {bin} should be ~0, got {mean}"
            );
            for t in 0..frames {
                let v = feats[t * WESPEAKER_FBANK_BINS + bin];
                assert!(v.is_finite());
                max_abs = max_abs.max(v.abs());
            }
        }
        assert!(max_abs > 1e-3, "CMN features should preserve spectral variation");

        // Normalized f32 input in [-1, 1] scaled by 32768.0 must match i16 values closely.
        let pcm_f32: Vec<f32> = pcm.iter().map(|&s| f32::from(s) / 32_768.0).collect();
        let (frames_f32, feats_f32) =
            extract_wespeaker_fbank_from_f32(&pcm_f32).expect("f32 fbank extraction");
        assert_eq!(frames_f32, frames);
        let max_diff = feats
            .iter()
            .zip(feats_f32.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-4, "expected f32*32768 parity with i16, diff={max_diff}");
    }
}
