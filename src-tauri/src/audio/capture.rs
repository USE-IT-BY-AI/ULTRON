use super::{AudioError, COMMAND_SAMPLE_RATE_HZ};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInputFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

pub trait AudioInputStream: Send {}

pub type AudioSampleSink = Box<dyn FnMut(&[f32]) + Send>;

pub trait AudioInputAdapter: Send + Sync {
    fn open_input_stream(
        &self,
        on_interleaved_f32: AudioSampleSink,
    ) -> Result<(AudioInputFormat, Box<dyn AudioInputStream>), AudioError>;
}

const RESAMPLE_CHUNK_FRAMES: usize = 1024;

pub struct MonoResampler16k {
    channels: usize,
    pending_mono: Vec<f32>,
    pending_interleaved_remainder: Vec<f32>,
    resampler: Option<Async<f32>>,
    output_scratch: Vec<f32>,
}

impl MonoResampler16k {
    pub fn new(input_rate: u32, channels: u16) -> Result<Self, AudioError> {
        if input_rate == 0 || channels == 0 {
            return Err(AudioError::Resample(format!(
                "invalid audio format: {input_rate} Hz / {channels} ch"
            )));
        }

        let resampler = if input_rate == COMMAND_SAMPLE_RATE_HZ {
            None
        } else {
            let ratio = f64::from(COMMAND_SAMPLE_RATE_HZ) / f64::from(input_rate);
            let params = SincInterpolationParameters::new(64, WindowFunction::Blackman2)
                .oversampling_factor(128)
                .interpolation(SincInterpolationType::Linear);
            let inner = Async::<f32>::new_sinc(
                ratio,
                1.05,
                &params,
                RESAMPLE_CHUNK_FRAMES,
                1,
                FixedAsync::Input,
            )
            .map_err(|e| AudioError::Resample(format!("failed to create rubato resampler: {e}")))?;
            Some(inner)
        };

        let out_cap = resampler
            .as_ref()
            .map(|r| r.output_frames_max().max(RESAMPLE_CHUNK_FRAMES))
            .unwrap_or(RESAMPLE_CHUNK_FRAMES);

        Ok(Self {
            channels: channels as usize,
            pending_mono: Vec::with_capacity(RESAMPLE_CHUNK_FRAMES * 2),
            pending_interleaved_remainder: Vec::new(),
            resampler,
            output_scratch: vec![0.0; out_cap],
        })
    }

    pub fn push_interleaved(&mut self, interleaved: &[f32]) -> Result<Vec<f32>, AudioError> {
        if interleaved.is_empty() {
            return Ok(Vec::new());
        }

        if self.channels == 1 {
            self.pending_mono.extend_from_slice(interleaved);
        } else {
            self.pending_interleaved_remainder
                .extend_from_slice(interleaved);
            let complete_samples =
                (self.pending_interleaved_remainder.len() / self.channels) * self.channels;
            let inv_ch = 1.0 / (self.channels as f32);
            for frame in self.pending_interleaved_remainder[..complete_samples]
                .chunks_exact(self.channels)
            {
                let sum: f32 = frame.iter().copied().sum();
                self.pending_mono.push(sum * inv_ch);
            }
            self.pending_interleaved_remainder.drain(..complete_samples);
        }

        let Some(ref mut resampler) = self.resampler else {
            let out = std::mem::take(&mut self.pending_mono);
            return Ok(out);
        };

        let mut output_16k = Vec::new();
        let mut consumed = 0usize;

        loop {
            let needed = resampler.input_frames_next();
            if self.pending_mono.len() - consumed < needed {
                break;
            }
            let out_max = resampler.output_frames_next();
            if self.output_scratch.len() < out_max {
                self.output_scratch.resize(out_max, 0.0);
            }

            let slice = &self.pending_mono[consumed..consumed + needed];
            let in_adapter = InterleavedSlice::new(slice, 1, needed)
                .map_err(|e| AudioError::Resample(format!("input adapter error: {e}")))?;
            let mut out_adapter = InterleavedSlice::new_mut(&mut self.output_scratch, 1, out_max)
                .map_err(|e| AudioError::Resample(format!("output adapter error: {e}")))?;

            let indexing = Indexing::new();
            let (nbr_in, nbr_out) = resampler
                .process_into_buffer(&in_adapter, &mut out_adapter, Some(&indexing))
                .map_err(|e| AudioError::Resample(format!("rubato process failed: {e}")))?;

            consumed += nbr_in;
            output_16k.extend_from_slice(&self.output_scratch[..nbr_out]);
        }

        if consumed > 0 {
            self.pending_mono.drain(..consumed);
        }

        Ok(output_16k)
    }
}

pub struct CpalAudioInputAdapter;

struct CpalStreamHandle {
    _stream: cpal::Stream,
}

// SAFETY: CoreAudio `cpal::Stream` can be held and dropped from the host controller thread.
unsafe impl Send for CpalStreamHandle {}
impl AudioInputStream for CpalStreamHandle {}

fn forward_converted_chunks<T: Copy>(
    data: &[T],
    convert: impl Fn(T) -> f32,
    sink: &mut AudioSampleSink,
) {
    let mut stack_buf = [0.0f32; 512];
    for chunk in data.chunks(stack_buf.len()) {
        for (dst, &src) in stack_buf.iter_mut().zip(chunk.iter()) {
            *dst = convert(src);
        }
        sink(&stack_buf[..chunk.len()]);
    }
}

impl AudioInputAdapter for CpalAudioInputAdapter {
    fn open_input_stream(
        &self,
        mut on_interleaved_f32: AudioSampleSink,
    ) -> Result<(AudioInputFormat, Box<dyn AudioInputStream>), AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| AudioError::Capture("no default input device found".to_string()))?;
        let supported = device
            .default_input_config()
            .map_err(|e| AudioError::Capture(format!("failed to query default input config: {e}")))?;

        let sample_rate = supported.sample_rate();
        let channels = supported.channels();
        let sample_format = supported.sample_format();
        let stream_config: cpal::StreamConfig = supported.into();

        let err_fn = |err| {
            eprintln!("ULTRON CoreAudio input stream error: {err}");
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                stream_config,
                move |data: &[f32], _| on_interleaved_f32(data),
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                stream_config,
                move |data: &[i16], _| {
                    forward_converted_chunks(
                        data,
                        |s| f32::from(s) / 32_768.0,
                        &mut on_interleaved_f32,
                    );
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_input_stream(
                stream_config,
                move |data: &[i32], _| {
                    forward_converted_chunks(
                        data,
                        |s| (s as f64 / 2_147_483_648.0) as f32,
                        &mut on_interleaved_f32,
                    );
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_input_stream(
                stream_config,
                move |data: &[u16], _| {
                    forward_converted_chunks(
                        data,
                        |s| (f32::from(s) - 32_768.0) / 32_768.0,
                        &mut on_interleaved_f32,
                    );
                },
                err_fn,
                None,
            ),
            other => {
                return Err(AudioError::Capture(format!(
                    "unsupported native sample format: {other:?}"
                )));
            }
        }
        .map_err(|e| AudioError::Capture(format!("failed to build input stream: {e}")))?;

        stream
            .play()
            .map_err(|e| AudioError::Capture(format!("failed to start input stream: {e}")))?;

        Ok((
            AudioInputFormat {
                sample_rate,
                channels,
            },
            Box::new(CpalStreamHandle { _stream: stream }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmixes_stereo_48khz_and_resamples_to_16khz_mono_via_rubato() {
        let mut resampler = MonoResampler16k::new(48_000, 2).expect("48kHz stereo resampler");
        let total_frames = 48_000usize;
        let mut interleaved = Vec::with_capacity(total_frames * 2);
        for i in 0..total_frames {
            let t = i as f32 / 48_000.0;
            let s = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.5;
            interleaved.push(s);
            interleaved.push(s);
        }

        let mut out_16k = Vec::new();
        for chunk in interleaved.chunks(4096) {
            out_16k.extend(resampler.push_interleaved(chunk).expect("resample chunk"));
        }

        // 1 second of 48 kHz stereo -> ~16,000 mono 16 kHz samples (minus small sinc filter delay)
        assert!(
            (15_000..=16_500).contains(&out_16k.len()),
            "expected ~16k samples at 16kHz, got {}",
            out_16k.len()
        );
        let peak = out_16k.iter().copied().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak > 0.35 && peak < 0.65, "unexpected resampled amplitude: {peak}");
    }
}
