use super::ort_support::create_cpu_ep_session;
use super::AudioError;
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;

pub const VAD_FRAME_SAMPLES: usize = 512; // 32 ms @ 16 kHz
pub const VAD_CONTEXT_SAMPLES: usize = 64;

pub trait VadDetector: Send {
    fn speech_probability(&mut self, samples_512: &[f32]) -> Result<f32, AudioError>;
    fn reset(&mut self);
}

pub struct SileroVadV5 {
    session: Session,
    context: [f32; VAD_CONTEXT_SAMPLES],
    state: Vec<f32>,
}

impl SileroVadV5 {
    pub fn from_file(path: &Path) -> Result<Self, AudioError> {
        let session = create_cpu_ep_session(path)?;
        Ok(Self::from_session(session))
    }

    pub fn from_session(session: Session) -> Self {
        Self {
            session,
            context: [0.0; VAD_CONTEXT_SAMPLES],
            state: vec![0.0; 2 * 128],
        }
    }
}

impl VadDetector for SileroVadV5 {
    fn speech_probability(&mut self, samples_512: &[f32]) -> Result<f32, AudioError> {
        if samples_512.len() != VAD_FRAME_SAMPLES {
            return Err(AudioError::InvalidPcm(format!(
                "Silero VAD v5 requires {VAD_FRAME_SAMPLES} samples (32 ms @ 16 kHz), got {}",
                samples_512.len()
            )));
        }

        let mut window = Vec::with_capacity(VAD_CONTEXT_SAMPLES + VAD_FRAME_SAMPLES);
        window.extend_from_slice(&self.context);
        window.extend_from_slice(samples_512);

        let input_tensor = Tensor::from_array(([1usize, window.len()], window))
            .map_err(|e| AudioError::Onnx(format!("VAD input tensor failed: {e}")))?;
        let state_tensor = Tensor::from_array(([2usize, 1, 128], self.state.clone()))
            .map_err(|e| AudioError::Onnx(format!("VAD state tensor failed: {e}")))?;
        let sr_tensor = Tensor::from_array(([1usize], vec![16_000i64]))
            .map_err(|e| AudioError::Onnx(format!("VAD sample rate tensor failed: {e}")))?;

        let outputs = self
            .session
            .run(ort::inputs![
                "input" => input_tensor,
                "state" => state_tensor,
                "sr" => sr_tensor
            ])
            .map_err(|e| AudioError::Onnx(format!("Silero VAD inference failed: {e}")))?;

        let (_, prob_data) = outputs["output"]
            .try_extract_tensor::<f32>()
            .map_err(|e| AudioError::Onnx(format!("VAD output extraction failed: {e}")))?;
        let prob = *prob_data
            .first()
            .ok_or_else(|| AudioError::Onnx("Silero VAD output tensor was empty".to_string()))?;

        let (_, state_data) = outputs["stateN"]
            .try_extract_tensor::<f32>()
            .map_err(|e| AudioError::Onnx(format!("VAD stateN extraction failed: {e}")))?;
        if state_data.len() != self.state.len() {
            return Err(AudioError::Onnx(format!(
                "unexpected Silero VAD stateN length: expected {}, got {}",
                self.state.len(),
                state_data.len()
            )));
        }
        self.state.copy_from_slice(state_data);
        self.context
            .copy_from_slice(&samples_512[VAD_FRAME_SAMPLES - VAD_CONTEXT_SAMPLES..]);

        Ok(if prob.is_finite() {
            prob.clamp(0.0, 1.0)
        } else {
            0.0
        })
    }

    fn reset(&mut self) {
        self.context.fill(0.0);
        self.state.fill(0.0);
    }
}

#[derive(Default)]
pub struct NoopVadDetector;

impl VadDetector for NoopVadDetector {
    fn speech_probability(&mut self, _samples_512: &[f32]) -> Result<f32, AudioError> {
        Ok(0.0)
    }

    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::super::ort_support::create_cpu_ep_session_from_memory;
    use super::super::ort_support::test_support::{
        encode_bytes_field, encode_float_value_info, encode_varint_field,
    };
    use super::*;

    fn build_minimal_silero_like_onnx() -> Vec<u8> {
        let mut node_out = Vec::new();
        encode_bytes_field(1, b"input", &mut node_out);
        encode_bytes_field(2, b"output", &mut node_out);
        encode_bytes_field(4, b"Identity", &mut node_out);

        let mut node_state = Vec::new();
        encode_bytes_field(1, b"state", &mut node_state);
        encode_bytes_field(2, b"stateN", &mut node_state);
        encode_bytes_field(4, b"Identity", &mut node_state);

        let mut node_sr = Vec::new();
        encode_bytes_field(1, b"sr", &mut node_sr);
        encode_bytes_field(2, b"sr_out", &mut node_sr);
        encode_bytes_field(4, b"Identity", &mut node_sr);

        let mut int64_tensor = Vec::new();
        encode_varint_field(1, 7, &mut int64_tensor);
        let mut int64_type = Vec::new();
        encode_bytes_field(1, &int64_tensor, &mut int64_type);
        let mut sr_info = Vec::new();
        encode_bytes_field(1, b"sr", &mut sr_info);
        encode_bytes_field(2, &int64_type, &mut sr_info);

        let mut graph = Vec::new();
        encode_bytes_field(1, &node_out, &mut graph);
        encode_bytes_field(1, &node_state, &mut graph);
        encode_bytes_field(1, &node_sr, &mut graph);
        encode_bytes_field(2, b"test_silero_like", &mut graph);
        encode_bytes_field(11, &encode_float_value_info("input"), &mut graph);
        encode_bytes_field(11, &encode_float_value_info("state"), &mut graph);
        encode_bytes_field(11, &sr_info, &mut graph);
        encode_bytes_field(12, &encode_float_value_info("output"), &mut graph);
        encode_bytes_field(12, &encode_float_value_info("stateN"), &mut graph);

        let mut opset = Vec::new();
        encode_varint_field(2, 13, &mut opset);

        let mut model = Vec::new();
        encode_varint_field(1, 7, &mut model);
        encode_bytes_field(7, &graph, &mut model);
        encode_bytes_field(8, &opset, &mut model);
        model
    }

    #[test]
    fn silero_vad_v5_passes_64_sample_context_and_recurrent_state_through_ort() {
        let session = create_cpu_ep_session_from_memory(&build_minimal_silero_like_onnx())
            .expect("create silero-like CPU EP session");
        let mut vad = SileroVadV5::from_session(session);

        let mut frame1 = vec![0.0f32; VAD_FRAME_SAMPLES];
        frame1[VAD_FRAME_SAMPLES - VAD_CONTEXT_SAMPLES] = 0.75;
        let p1 = vad.speech_probability(&frame1).expect("frame 1");
        assert_eq!(p1, 0.0);

        let frame2 = vec![0.25f32; VAD_FRAME_SAMPLES];
        let p2 = vad.speech_probability(&frame2).expect("frame 2");
        assert!(
            (p2 - 0.75).abs() < 1e-5,
            "expected carried 64-sample context, got {p2}"
        );

        vad.reset();
        let p3 = vad.speech_probability(&frame2).expect("frame after reset");
        assert_eq!(p3, 0.0);
    }
}
