use super::mel::{PureRustMelSpectrogram, OWW_CHUNK_SAMPLES, OWW_MEL_BINS, OWW_MEL_WINDOW_FRAMES};
use super::AudioError;
use ort::environment::Environment;
use ort::session::builder::SessionBuilder;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const VAD_FRAME_SAMPLES: usize = 512; // 32 ms @ 16 kHz
pub const VAD_CONTEXT_SAMPLES: usize = 64;
pub const OWW_EMBEDDING_DIM: usize = 96;
pub const OWW_EMBEDDING_WINDOW_FRAMES: usize = 16;
pub const OWW_WARMUP_FRAMES: usize = 5;

const FORBIDDEN_CC_BY_NC_SA_PREFIXES: &[&str] = &[
    "melspectrogram",
    "embedding_model",
    "alexa",
    "hey_jarvis",
    "hey_mycroft",
    "hey_rhasspy",
    "timers",
    "weather",
    "ok_nabu",
];

pub trait VadDetector: Send {
    fn speech_probability(&mut self, samples_512: &[f32]) -> Result<f32, AudioError>;
    fn reset(&mut self);
}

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

static SHARED_ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

pub fn shared_ort_environment() -> Result<Environment, AudioError> {
    let result = SHARED_ORT_ENV.get_or_init(|| {
        ort::init()
            .with_name("ultron-audio")
            .with_telemetry(false)
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
            .build()
            .map_err(|e| e.to_string())
    });

    match result {
        Ok(env) => Ok(env.clone()),
        Err(msg) => Err(AudioError::Onnx(format!(
            "failed to initialize ONNX Runtime environment: {msg}"
        ))),
    }
}

pub fn validate_gpl_clean_model_path(path: &Path) -> Result<(), AudioError> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AudioError::Onnx(format!("invalid model path: {}", path.display())))?
        .to_ascii_lowercase();

    for prefix in FORBIDDEN_CC_BY_NC_SA_PREFIXES {
        if file_name == format!("{prefix}.onnx")
            || file_name.starts_with(&format!("{prefix}_"))
            || file_name.starts_with(&format!("{prefix}-"))
        {
            return Err(AudioError::LicenseViolation(format!(
                "refusing CC BY-NC-SA or license-ambiguous OpenWakeWord asset '{file_name}'; use PureRustMelSpectrogram + Apache-2.0 speech_embedding + custom ULTRON classifier"
            )));
        }
    }

    let license_sidecar = path.with_extension("onnx.license");
    if let Ok(text) = std::fs::read_to_string(&license_sidecar) {
        let lower = text.to_ascii_lowercase();
        if lower.contains("cc-by-nc") || lower.contains("noncommercial") {
            return Err(AudioError::LicenseViolation(format!(
                "model sidecar {} declares non-commercial license incompatible with GPL-3.0-only",
                license_sidecar.display()
            )));
        }
    }

    Ok(())
}

fn cpu_ep_session_builder() -> Result<SessionBuilder, AudioError> {
    let env = shared_ort_environment()?;
    let build = || -> ort::Result<SessionBuilder> {
        let builder = Session::builder(&env)?
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])?
            .with_intra_threads(1)?
            .with_inter_threads(1)?
            .with_parallel_execution(false)?;
        Ok(builder)
    };
    build().map_err(|e| AudioError::Onnx(format!("failed to configure single-threaded CPU EP: {e}")))
}

pub fn create_cpu_ep_session(path: &Path) -> Result<Session, AudioError> {
    validate_gpl_clean_model_path(path)?;
    cpu_ep_session_builder()?
        .commit_from_file(path)
        .map_err(|e| AudioError::Onnx(format!("failed to load ONNX model {}: {e}", path.display())))
}

pub fn create_cpu_ep_session_from_memory(bytes: &[u8]) -> Result<Session, AudioError> {
    cpu_ep_session_builder()?
        .commit_from_memory(bytes)
        .map_err(|e| AudioError::Onnx(format!("failed to load in-memory ONNX model: {e}")))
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

pub struct OrtSpeechEmbedding {
    session: Session,
}

impl OrtSpeechEmbedding {
    pub fn from_file(path: &Path) -> Result<Self, AudioError> {
        let session = create_cpu_ep_session(path)?;
        Ok(Self { session })
    }

    pub fn from_session(session: Session) -> Self {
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

    pub fn from_session(session: Session) -> Self {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandbyModelPaths {
    pub silero_vad: PathBuf,
    pub speech_embedding: PathBuf,
    pub wakeword_classifier: PathBuf,
}

impl StandbyModelPaths {
    pub fn discover(resource_dir: Option<&Path>) -> Option<Self> {
        let mut dirs = Vec::new();
        if let Ok(env_dir) = std::env::var("ULTRON_MODELS_DIR") {
            dirs.push(PathBuf::from(env_dir));
        }
        if let Some(res) = resource_dir {
            dirs.push(res.join("models"));
            dirs.push(res.to_path_buf());
        }
        if let Some(repo_root) = Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
            dirs.push(repo_root.join("assets/models"));
        }
        if let Ok(cwd) = std::env::current_dir() {
            dirs.push(cwd.join("assets/models"));
        }

        for dir in dirs {
            let vad = if dir.join("silero_vad_16k_op15.onnx").exists() {
                dir.join("silero_vad_16k_op15.onnx")
            } else {
                dir.join("silero_vad.onnx")
            };
            let emb = dir.join("speech_embedding.onnx");
            let wake = dir.join("ultron_wakeword.onnx");
            if vad.exists() && emb.exists() && wake.exists() {
                return Some(Self {
                    silero_vad: vad,
                    speech_embedding: emb,
                    wakeword_classifier: wake,
                });
            }
        }
        None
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
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }

    fn encode_bytes_field(field_num: u32, payload: &[u8], out: &mut Vec<u8>) {
        encode_varint(((field_num as u64) << 3) | 2, out);
        encode_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    fn encode_varint_field(field_num: u32, value: u64, out: &mut Vec<u8>) {
        encode_varint((field_num as u64) << 3, out);
        encode_varint(value, out);
    }

    fn encode_float_value_info(name: &str) -> Vec<u8> {
        let mut tensor_type = Vec::new();
        encode_varint_field(1, 1, &mut tensor_type); // elem_type = FLOAT (1)
        let mut type_proto = Vec::new();
        encode_bytes_field(1, &tensor_type, &mut type_proto); // tensor_type
        let mut value_info = Vec::new();
        encode_bytes_field(1, name.as_bytes(), &mut value_info);
        encode_bytes_field(2, &type_proto, &mut value_info);
        value_info
    }

    fn build_minimal_identity_onnx() -> Vec<u8> {
        let mut node = Vec::new();
        encode_bytes_field(1, b"x", &mut node);
        encode_bytes_field(2, b"y", &mut node);
        encode_bytes_field(4, b"Identity", &mut node);

        let mut graph = Vec::new();
        encode_bytes_field(1, &node, &mut graph);
        encode_bytes_field(2, b"test_identity", &mut graph);
        encode_bytes_field(11, &encode_float_value_info("x"), &mut graph);
        encode_bytes_field(12, &encode_float_value_info("y"), &mut graph);

        let mut opset = Vec::new();
        encode_varint_field(2, 13, &mut opset);

        let mut model = Vec::new();
        encode_varint_field(1, 7, &mut model);
        encode_bytes_field(7, &graph, &mut model);
        encode_bytes_field(8, &opset, &mut model);
        model
    }

    fn build_minimal_silero_like_onnx() -> Vec<u8> {
        let mut node_out = Vec::new();
        encode_bytes_field(1, b"input", &mut node_out);
        encode_bytes_field(2, b"output", &mut node_out);
        encode_bytes_field(4, b"Identity", &mut node_out);

        let mut node_state = Vec::new();
        encode_bytes_field(1, b"state", &mut node_state);
        encode_bytes_field(2, b"stateN", &mut node_state);
        encode_bytes_field(4, b"Identity", &mut node_state);

        // Keep `sr` referenced in graph inputs using Identity -> sr_out
        let mut node_sr = Vec::new();
        encode_bytes_field(1, b"sr", &mut node_sr);
        encode_bytes_field(2, b"sr_out", &mut node_sr);
        encode_bytes_field(4, b"Identity", &mut node_sr);

        let mut int64_tensor = Vec::new();
        encode_varint_field(1, 7, &mut int64_tensor); // INT64 = 7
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
        assert_eq!(p1, 0.0); // first 64 context samples were zero initially

        let frame2 = vec![0.25f32; VAD_FRAME_SAMPLES];
        let p2 = vad.speech_probability(&frame2).expect("frame 2");
        assert!((p2 - 0.75).abs() < 1e-5, "expected carried 64-sample context, got {p2}");

        vad.reset();
        let p3 = vad.speech_probability(&frame2).expect("frame after reset");
        assert_eq!(p3, 0.0);
    }

    #[test]
    fn rejects_cc_by_nc_sa_and_ambiguous_openwakeword_model_files() {
        for forbidden in [
            "assets/models/melspectrogram.onnx",
            "assets/models/embedding_model.onnx",
            "assets/models/alexa_v0.1.onnx",
            "assets/models/hey_jarvis_v0.1.onnx",
            "assets/models/hey_mycroft_v0.1.onnx",
            "assets/models/hey_rhasspy_v0.1.onnx",
        ] {
            assert!(
                matches!(
                    validate_gpl_clean_model_path(Path::new(forbidden)),
                    Err(AudioError::LicenseViolation(_))
                ),
                "expected license rejection for {forbidden}"
            );
        }

        for allowed in [
            "assets/models/silero_vad_16k_op15.onnx",
            "assets/models/speech_embedding.onnx",
            "assets/models/ultron_wakeword.onnx",
        ] {
            validate_gpl_clean_model_path(Path::new(allowed))
                .expect("GPL-clean model path should be accepted");
        }
    }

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
