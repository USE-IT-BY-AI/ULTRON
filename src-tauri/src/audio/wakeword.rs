use super::mel::{PureRustMelSpectrogram, OWW_CHUNK_SAMPLES, OWW_MEL_BINS, OWW_MEL_WINDOW_FRAMES};
use super::ort_support::create_cpu_ep_session;
use super::AudioError;
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;

pub const OWW_EMBEDDING_DIM: usize = 96;
pub const OWW_EMBEDDING_WINDOW_FRAMES: usize = 16;
pub const OWW_WARMUP_FRAMES: usize = 5;

pub trait WakeWordDetector: Send {
    fn process_chunk_1280(&mut self, samples_1280: &[f32]) -> Result<f32, AudioError>;
    fn reset(&mut self);
}

pub trait SpeechEmbeddingStage: Send {
    fn embed_mel_76x32(&mut self, mel_76x32: &[f32]) -> Result<[f32; OWW_EMBEDDING_DIM], AudioError>;
}

pub trait WakeWordClassifierStage: Send {
    fn score_embeddings_16x96(&mut self, embeddings_16x96: &[f32]) -> Result<f32, AudioError>;
}

pub struct OrtSpeechEmbedding {
    session: Session,
}

impl OrtSpeechEmbedding {
    pub fn from_file(path: &Path) -> Result<Self, AudioError> {
        let session = create_cpu_ep_session(path)?;
        Ok(Self { session })
    }

    #[cfg(test)]
    pub(crate) fn from_session(session: Session) -> Self {
        Self { session }
    }
}

impl SpeechEmbeddingStage for OrtSpeechEmbedding {
    fn embed_mel_76x32(&mut self, mel_76x32: &[f32]) -> Result<[f32; OWW_EMBEDDING_DIM], AudioError> {
        let expected = OWW_MEL_WINDOW_FRAMES * OWW_MEL_BINS;
        if mel_76x32.len() != expected {
            return Err(AudioError::InvalidPcm(format!(
                "speech_embedding requires {expected} mel elements (76x32), got {}",
                mel_76x32.len()
            )));
        }

        let input_tensor = Tensor::from_array((
            [1usize, OWW_MEL_WINDOW_FRAMES, OWW_MEL_BINS, 1],
            mel_76x32.to_vec(),
        ))
        .map_err(|e| AudioError::Onnx(format!("speech_embedding input tensor failed: {e}")))?;

        let outputs = self
            .session
            .run(ort::inputs![input_tensor])
            .map_err(|e| AudioError::Onnx(format!("speech_embedding inference failed: {e}")))?;

        let (_, emb_data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| AudioError::Onnx(format!("speech_embedding output extraction failed: {e}")))?;
        if emb_data.len() < OWW_EMBEDDING_DIM {
            return Err(AudioError::Onnx(format!(
                "speech_embedding output shorter than {OWW_EMBEDDING_DIM}: {}",
                emb_data.len()
            )));
        }
        let mut out = [0.0f32; OWW_EMBEDDING_DIM];
        out.copy_from_slice(&emb_data[..OWW_EMBEDDING_DIM]);
        Ok(out)
    }
}

pub struct OrtWakeWordClassifier {
    session: Session,
}

impl OrtWakeWordClassifier {
    pub fn from_file(path: &Path) -> Result<Self, AudioError> {
        let session = create_cpu_ep_session(path)?;
        Ok(Self { session })
    }

    #[cfg(test)]
    pub(crate) fn from_session(session: Session) -> Self {
        Self { session }
    }
}

impl WakeWordClassifierStage for OrtWakeWordClassifier {
    fn score_embeddings_16x96(&mut self, embeddings_16x96: &[f32]) -> Result<f32, AudioError> {
        let expected = OWW_EMBEDDING_WINDOW_FRAMES * OWW_EMBEDDING_DIM;
        if embeddings_16x96.len() != expected {
            return Err(AudioError::InvalidPcm(format!(
                "wakeword classifier requires {expected} embedding elements (16x96), got {}",
                embeddings_16x96.len()
            )));
        }

        let input_tensor = Tensor::from_array((
            [1usize, OWW_EMBEDDING_WINDOW_FRAMES, OWW_EMBEDDING_DIM],
            embeddings_16x96.to_vec(),
        ))
        .map_err(|e| AudioError::Onnx(format!("wakeword classifier input tensor failed: {e}")))?;

        let outputs = self
            .session
            .run(ort::inputs![input_tensor])
            .map_err(|e| AudioError::Onnx(format!("wakeword classifier inference failed: {e}")))?;

        let (_, score_data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| AudioError::Onnx(format!("wakeword classifier output failed: {e}")))?;
        let score = *score_data
            .first()
            .ok_or_else(|| AudioError::Onnx("wakeword classifier output was empty".to_string()))?;

        Ok(if score.is_finite() {
            score.clamp(0.0, 1.0)
        } else {
            0.0
        })
    }
}

pub struct OpenWakeWordDetector {
    mel: PureRustMelSpectrogram,
    embedding: Box<dyn SpeechEmbeddingStage>,
    classifier: Box<dyn WakeWordClassifierStage>,
    embedding_buffer: Vec<f32>,
    warmup_frames_seen: usize,
}

impl OpenWakeWordDetector {
    pub fn new(
        embedding: Box<dyn SpeechEmbeddingStage>,
        classifier: Box<dyn WakeWordClassifierStage>,
    ) -> Result<Self, AudioError> {
        Ok(Self {
            mel: PureRustMelSpectrogram::new()?,
            embedding,
            classifier,
            embedding_buffer: vec![0.0; OWW_EMBEDDING_WINDOW_FRAMES * OWW_EMBEDDING_DIM],
            warmup_frames_seen: 0,
        })
    }

    pub fn from_files(
        speech_embedding_onnx: &Path,
        wakeword_classifier_onnx: &Path,
    ) -> Result<Self, AudioError> {
        let embedding = OrtSpeechEmbedding::from_file(speech_embedding_onnx)?;
        let classifier = OrtWakeWordClassifier::from_file(wakeword_classifier_onnx)?;
        Self::new(Box::new(embedding), Box::new(classifier))
    }
}

impl WakeWordDetector for OpenWakeWordDetector {
    fn process_chunk_1280(&mut self, samples_1280: &[f32]) -> Result<f32, AudioError> {
        if samples_1280.len() != OWW_CHUNK_SAMPLES {
            return Err(AudioError::InvalidPcm(format!(
                "OpenWakeWord requires {OWW_CHUNK_SAMPLES} samples (80 ms @ 16 kHz), got {}",
                samples_1280.len()
            )));
        }

        let mel_76x32 = self.mel.push_normalized_1280(samples_1280)?;
        let emb = self.embedding.embed_mel_76x32(mel_76x32)?;

        let keep = (OWW_EMBEDDING_WINDOW_FRAMES - 1) * OWW_EMBEDDING_DIM;
        self.embedding_buffer.copy_within(OWW_EMBEDDING_DIM.., 0);
        self.embedding_buffer[keep..].copy_from_slice(&emb);

        let score = self
            .classifier
            .score_embeddings_16x96(&self.embedding_buffer)?;
        self.warmup_frames_seen = self.warmup_frames_seen.saturating_add(1);
        if self.warmup_frames_seen <= OWW_WARMUP_FRAMES {
            return Ok(0.0);
        }
        Ok(score)
    }

    fn reset(&mut self) {
        self.mel.reset();
        self.embedding_buffer.fill(0.0);
        self.warmup_frames_seen = 0;
    }
}

#[derive(Default)]
pub struct NoopWakeWordDetector;

impl WakeWordDetector for NoopWakeWordDetector {
    fn process_chunk_1280(&mut self, _samples_1280: &[f32]) -> Result<f32, AudioError> {
        Ok(0.0)
    }

    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::super::ort_support::create_cpu_ep_session_from_memory;
    use super::super::ort_support::test_support::build_minimal_identity_onnx;
    use super::*;

    #[test]
    fn openwakeword_pipeline_runs_pure_rust_mel_and_zeros_first_five_warmup_frames() {
        struct MeanMelEmbedding;
        impl SpeechEmbeddingStage for MeanMelEmbedding {
            fn embed_mel_76x32(&mut self, mel_76x32: &[f32]) -> Result<[f32; OWW_EMBEDDING_DIM], AudioError> {
                assert_eq!(mel_76x32.len(), OWW_MEL_WINDOW_FRAMES * OWW_MEL_BINS);
                let mean = mel_76x32.iter().copied().sum::<f32>() / mel_76x32.len() as f32;
                Ok([mean; OWW_EMBEDDING_DIM])
            }
        }

        struct MaxEmbeddingClassifier;
        impl WakeWordClassifierStage for MaxEmbeddingClassifier {
            fn score_embeddings_16x96(&mut self, embeddings_16x96: &[f32]) -> Result<f32, AudioError> {
                assert_eq!(embeddings_16x96.len(), OWW_EMBEDDING_WINDOW_FRAMES * OWW_EMBEDDING_DIM);
                Ok(0.95)
            }
        }

        let mut detector = OpenWakeWordDetector::new(
            Box::new(MeanMelEmbedding),
            Box::new(MaxEmbeddingClassifier),
        )
        .expect("build openwakeword pipeline");

        let chunk = vec![0.1f32; OWW_CHUNK_SAMPLES];
        for frame in 0..OWW_WARMUP_FRAMES {
            let score = detector.process_chunk_1280(&chunk).expect("warmup chunk");
            assert_eq!(score, 0.0, "frame {frame} during warmup must be zeroed");
        }
        let post_warmup = detector.process_chunk_1280(&chunk).expect("active chunk");
        assert!((post_warmup - 0.95).abs() < 1e-6);
    }

    #[test]
    fn single_threaded_ort_cpu_ep_runs_real_onnx_inference_for_stage_sessions() {
        let model_bytes = build_minimal_identity_onnx();
        let classifier_session = create_cpu_ep_session_from_memory(&model_bytes)
            .expect("create single-threaded CPU EP session");
        let mut classifier = OrtWakeWordClassifier::from_session(classifier_session);

        let mut embeddings = vec![0.0f32; OWW_EMBEDDING_WINDOW_FRAMES * OWW_EMBEDDING_DIM];
        embeddings[0] = 0.82;
        let score = classifier
            .score_embeddings_16x96(&embeddings)
            .expect("run real ort CPU EP inference");
        assert!((score - 0.82).abs() < 1e-5);

        let emb_session = create_cpu_ep_session_from_memory(&model_bytes)
            .expect("create second CPU EP session sharing environment");
        let mut embedding_stage = OrtSpeechEmbedding::from_session(emb_session);
        let mut mel = vec![0.0f32; OWW_MEL_WINDOW_FRAMES * OWW_MEL_BINS];
        mel[0] = 0.42;
        mel[95] = 0.77;
        let emb = embedding_stage
            .embed_mel_76x32(&mel)
            .expect("run real ort embedding inference");
        assert!((emb[0] - 0.42).abs() < 1e-5);
        assert!((emb[95] - 0.77).abs() < 1e-5);
    }
}
