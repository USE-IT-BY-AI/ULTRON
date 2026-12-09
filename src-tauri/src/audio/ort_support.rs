use super::AudioError;
use ort::environment::Environment;
use ort::session::builder::SessionBuilder;
use ort::session::Session;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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

#[cfg(test)]
pub(crate) fn create_cpu_ep_session_from_memory(bytes: &[u8]) -> Result<Session, AudioError> {
    cpu_ep_session_builder()?
        .commit_from_memory(bytes)
        .map_err(|e| AudioError::Onnx(format!("failed to load in-memory ONNX model: {e}")))
}

fn candidate_model_dirs(resource_dir: Option<&Path>) -> Vec<PathBuf> {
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
    dirs
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandbyModelPaths {
    pub silero_vad: PathBuf,
    pub speech_embedding: PathBuf,
    pub wakeword_classifier: PathBuf,
}

impl StandbyModelPaths {
    pub fn discover(resource_dir: Option<&Path>) -> Option<Self> {
        for dir in candidate_model_dirs(resource_dir) {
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

pub fn discover_voiceprint_model(resource_dir: Option<&Path>) -> Option<PathBuf> {
    for dir in candidate_model_dirs(resource_dir) {
        for filename in ["voxceleb_CAM++.onnx", "voxceleb_campplus.onnx"] {
            let path = dir.join(filename);
            if path.exists() {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod test_support {
    pub(crate) fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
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

    pub(crate) fn encode_bytes_field(field_num: u32, payload: &[u8], out: &mut Vec<u8>) {
        encode_varint(((field_num as u64) << 3) | 2, out);
        encode_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    pub(crate) fn encode_varint_field(field_num: u32, value: u64, out: &mut Vec<u8>) {
        encode_varint((field_num as u64) << 3, out);
        encode_varint(value, out);
    }

    pub(crate) fn encode_float_value_info(name: &str) -> Vec<u8> {
        let mut tensor_type = Vec::new();
        encode_varint_field(1, 1, &mut tensor_type); // elem_type = FLOAT (1)
        let mut type_proto = Vec::new();
        encode_bytes_field(1, &tensor_type, &mut type_proto);
        let mut value_info = Vec::new();
        encode_bytes_field(1, name.as_bytes(), &mut value_info);
        encode_bytes_field(2, &type_proto, &mut value_info);
        value_info
    }

    pub(crate) fn build_minimal_identity_onnx() -> Vec<u8> {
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
