use super::fbank::{extract_wespeaker_fbank_from_i16, WESPEAKER_FBANK_BINS};
use super::ort_support::create_cpu_ep_session;
use super::AudioError;
use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const WESPEAKER_EMBEDDING_DIM: usize = 512;
pub const ENROLLMENT_PHRASE_COUNT: usize = 3;
pub const MIN_VOICEPRINT_THRESHOLD: f32 = 0.40;
pub const MAX_VOICEPRINT_THRESHOLD: f32 = 0.95;
pub const DEFAULT_STANDARD_THRESHOLD: f32 = 0.60;
pub const DEFAULT_STRICT_THRESHOLD: f32 = 0.75;

pub fn validate_voiceprint_thresholds(standard: f32, strict: f32) -> Result<(), String> {
    if !standard.is_finite()
        || !strict.is_finite()
        || !(MIN_VOICEPRINT_THRESHOLD..=MAX_VOICEPRINT_THRESHOLD).contains(&standard)
        || !(MIN_VOICEPRINT_THRESHOLD..=MAX_VOICEPRINT_THRESHOLD).contains(&strict)
        || standard > strict
    {
        return Err(format!(
            "Voiceprint thresholds must satisfy {MIN_VOICEPRINT_THRESHOLD:.2} <= standard <= strict <= {MAX_VOICEPRINT_THRESHOLD:.2}"
        ));
    }
    Ok(())
}
pub const DEFAULT_CONSECUTIVE_FAILURE_LIMIT: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceprintStatus {
    Unenrolled,
    Enrolled,
    SkippedPttOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationTier {
    Standard,
    Strict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceprintSnapshot {
    pub status: VoiceprintStatus,
    pub enrolled_at_epoch_ms: Option<u64>,
    pub phrases_required: usize,
    pub standard_threshold: f32,
    pub strict_threshold: f32,
    pub model_available: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerificationOutcome {
    pub score: f32,
    pub threshold: f32,
    pub tier: VerificationTier,
    pub passed: bool,
}

pub trait VoiceprintEmbedder: Send {
    fn embed_pcm_i16(&mut self, samples: &[i16]) -> Result<Vec<f32>, AudioError>;
}

pub trait VoiceprintModelFactory: Send + Sync {
    fn load(&self) -> Result<Box<dyn VoiceprintEmbedder>, AudioError>;
    fn is_available(&self) -> bool;
}

pub struct FileVoiceprintModelFactory {
    model_path: Option<PathBuf>,
}

impl FileVoiceprintModelFactory {
    pub fn new(model_path: Option<PathBuf>) -> Self {
        Self { model_path }
    }
}

impl VoiceprintModelFactory for FileVoiceprintModelFactory {
    fn load(&self) -> Result<Box<dyn VoiceprintEmbedder>, AudioError> {
        let Some(ref path) = self.model_path else {
            return Err(AudioError::Onnx(
                "WeSpeaker CAM++ model (voxceleb_CAM++.onnx) not found".to_string(),
            ));
        };
        Ok(Box::new(WeSpeakerCamPlusPlus::from_file(path)?))
    }

    fn is_available(&self) -> bool {
        self.model_path.as_ref().is_some_and(|p| p.exists())
    }
}

pub struct WeSpeakerCamPlusPlus {
    session: Session,
}

impl WeSpeakerCamPlusPlus {
    pub fn from_file(path: &Path) -> Result<Self, AudioError> {
        let session = create_cpu_ep_session(path)?;
        Ok(Self { session })
    }
}

impl VoiceprintEmbedder for WeSpeakerCamPlusPlus {
    fn embed_pcm_i16(&mut self, samples: &[i16]) -> Result<Vec<f32>, AudioError> {
        let (frames, feats) = extract_wespeaker_fbank_from_i16(samples)?;
        let input_tensor = Tensor::from_array(([1usize, frames, WESPEAKER_FBANK_BINS], feats))
            .map_err(|e| AudioError::Onnx(format!("CAM++ feats tensor failed: {e}")))?;

        let input_name = self
            .session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .unwrap_or_else(|| "feats".to_string());
        let inputs = ort::inputs![input_name.as_str() => input_tensor];
        let outputs = self
            .session
            .run(inputs)
            .map_err(|e| AudioError::Onnx(format!("CAM++ inference failed: {e}")))?;

        let (_, emb_data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| AudioError::Onnx(format!("CAM++ embedding extraction failed: {e}")))?;

        if emb_data.len() < WESPEAKER_EMBEDDING_DIM {
            return Err(AudioError::Onnx(format!(
                "CAM++ embedding shorter than {WESPEAKER_EMBEDDING_DIM}: {}",
                emb_data.len()
            )));
        }

        l2_normalize(&emb_data[..WESPEAKER_EMBEDDING_DIM])
    }
}

pub fn l2_normalize(vec: &[f32]) -> Result<Vec<f32>, AudioError> {
    if vec.is_empty() {
        return Err(AudioError::InvalidPcm(
            "embedding vector cannot be empty".to_string(),
        ));
    }
    if vec.iter().any(|v| !v.is_finite()) {
        return Err(AudioError::InvalidPcm(
            "embedding vector contains non-finite values".to_string(),
        ));
    }
    let norm_sq: f64 = vec.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    let norm = norm_sq.sqrt();
    if norm <= 1e-12 {
        return Err(AudioError::InvalidPcm(
            "embedding vector norm is zero".to_string(),
        ));
    }
    Ok(vec.iter().map(|&v| (f64::from(v) / norm) as f32).collect())
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Result<f32, AudioError> {
    if a.len() != b.len() || a.is_empty() {
        return Err(AudioError::InvalidPcm(format!(
            "cannot compute cosine similarity across mismatched dimensions ({} vs {})",
            a.len(),
            b.len()
        )));
    }
    let unit_a = l2_normalize(a)?;
    let unit_b = l2_normalize(b)?;
    let dot: f64 = unit_a
        .iter()
        .zip(unit_b.iter())
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum();
    Ok((dot.clamp(-1.0, 1.0)) as f32)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedVoiceprint {
    version: u32,
    status: VoiceprintStatus,
    embedding: Option<Vec<f32>>,
    enrolled_at_epoch_ms: Option<u64>,
    #[serde(default = "default_standard_threshold")]
    standard_threshold: f32,
    #[serde(default = "default_strict_threshold")]
    strict_threshold: f32,
}

fn default_standard_threshold() -> f32 {
    DEFAULT_STANDARD_THRESHOLD
}

fn default_strict_threshold() -> f32 {
    DEFAULT_STRICT_THRESHOLD
}

impl Default for PersistedVoiceprint {
    fn default() -> Self {
        Self {
            version: 1,
            status: VoiceprintStatus::Unenrolled,
            embedding: None,
            enrolled_at_epoch_ms: None,
            standard_threshold: DEFAULT_STANDARD_THRESHOLD,
            strict_threshold: DEFAULT_STRICT_THRESHOLD,
        }
    }
}

pub struct VoiceprintProfileStore {
    path: PathBuf,
    state: Mutex<PersistedVoiceprint>,
}

impl VoiceprintProfileStore {
    pub fn load_or_default(path: impl Into<PathBuf>) -> Result<Self, AudioError> {
        let path = path.into();
        let persisted = if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|e| {
                AudioError::Capture(format!("failed to read {}: {e}", path.display()))
            })?;
            let mut parsed: PersistedVoiceprint = serde_json::from_str(&raw).map_err(|e| {
                AudioError::InvalidPcm(format!(
                    "failed to parse voiceprint profile {}: {e}",
                    path.display()
                ))
            })?;
            normalize_loaded_profile(&mut parsed)?;
            parsed
        } else {
            PersistedVoiceprint::default()
        };

        Ok(Self {
            path,
            state: Mutex::new(persisted),
        })
    }

    pub fn snapshot(&self, model_available: bool) -> VoiceprintSnapshot {
        let guard = self.state.lock().expect("Voiceprint store lock");
        snapshot_from_persisted(&guard, model_available)
    }

    pub fn can_use_wake_word(&self) -> bool {
        let Ok(guard) = self.state.lock() else {
            return false;
        };
        guard.status == VoiceprintStatus::Enrolled
            && guard
                .embedding
                .as_ref()
                .is_some_and(|e| e.len() == WESPEAKER_EMBEDDING_DIM)
    }

    pub fn enrolled_centroid(&self) -> Option<Vec<f32>> {
        self.state.lock().ok().and_then(|g| g.embedding.clone())
    }

    pub fn threshold_for(&self, tier: VerificationTier) -> f32 {
        let Ok(guard) = self.state.lock() else {
            return match tier {
                VerificationTier::Standard => DEFAULT_STANDARD_THRESHOLD,
                VerificationTier::Strict => DEFAULT_STRICT_THRESHOLD,
            };
        };
        match tier {
            VerificationTier::Standard => guard.standard_threshold,
            VerificationTier::Strict => guard.strict_threshold,
        }
    }

    pub fn set_thresholds(&self, standard: f32, strict: f32) -> Result<(), AudioError> {
        validate_voiceprint_thresholds(standard, strict).map_err(AudioError::InvalidPcm)?;
        let mut guard = self.state.lock().map_err(|_| AudioError::LockPoisoned)?;
        guard.standard_threshold = standard;
        guard.strict_threshold = strict;
        Ok(())
    }

    pub fn enroll_embeddings(
        &self,
        embeddings: &[Vec<f32>],
        model_available: bool,
    ) -> Result<VoiceprintSnapshot, AudioError> {
        if embeddings.len() != ENROLLMENT_PHRASE_COUNT {
            return Err(AudioError::InvalidPcm(format!(
                "voiceprint enrollment requires exactly {ENROLLMENT_PHRASE_COUNT} spoken phrases, got {}",
                embeddings.len()
            )));
        }

        let mut centroid_acc = vec![0.0f64; WESPEAKER_EMBEDDING_DIM];
        for emb in embeddings {
            if emb.len() != WESPEAKER_EMBEDDING_DIM {
                return Err(AudioError::InvalidPcm(format!(
                    "expected {WESPEAKER_EMBEDDING_DIM}-dim embedding, got {}",
                    emb.len()
                )));
            }
            let unit = l2_normalize(emb)?;
            for (acc, &val) in centroid_acc.iter_mut().zip(unit.iter()) {
                *acc += f64::from(val);
            }
        }

        let mean: Vec<f32> = centroid_acc
            .into_iter()
            .map(|sum| (sum / ENROLLMENT_PHRASE_COUNT as f64) as f32)
            .collect();
        let centroid = l2_normalize(&mean)?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let mut guard = self.state.lock().map_err(|_| AudioError::LockPoisoned)?;
        let mut next = guard.clone();
        next.status = VoiceprintStatus::Enrolled;
        next.embedding = Some(centroid);
        next.enrolled_at_epoch_ms = Some(now_ms);
        self.persist(&next)?;
        *guard = next;
        Ok(snapshot_from_persisted(&guard, model_available))
    }

    fn set_non_enrolled_status(
        &self,
        status: VoiceprintStatus,
        model_available: bool,
    ) -> Result<VoiceprintSnapshot, AudioError> {
        let mut guard = self.state.lock().map_err(|_| AudioError::LockPoisoned)?;
        let mut next = guard.clone();
        next.status = status;
        next.embedding = None;
        next.enrolled_at_epoch_ms = None;
        self.persist(&next)?;
        *guard = next;
        Ok(snapshot_from_persisted(&guard, model_available))
    }

    pub fn skip_enrollment(&self, model_available: bool) -> Result<VoiceprintSnapshot, AudioError> {
        self.set_non_enrolled_status(VoiceprintStatus::SkippedPttOnly, model_available)
    }

    pub fn clear_enrollment(&self, model_available: bool) -> Result<VoiceprintSnapshot, AudioError> {
        self.set_non_enrolled_status(VoiceprintStatus::Unenrolled, model_available)
    }

    fn persist(&self, state: &PersistedVoiceprint) -> Result<(), AudioError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                AudioError::Capture(format!(
                    "failed to create directory {}: {e}",
                    parent.display()
                ))
            })?;
        }
        let json = serde_json::to_string_pretty(state)
            .map_err(|e| AudioError::Capture(format!("failed to serialize voiceprint: {e}")))?;
        fs::write(&self.path, json).map_err(|e| {
            AudioError::Capture(format!("failed to write {}: {e}", self.path.display()))
        })
    }
}

fn normalize_loaded_profile(parsed: &mut PersistedVoiceprint) -> Result<(), AudioError> {
    // Thresholds are security invariants fixed by the host build (ADR-0001), never weakened via JSON edits.
    parsed.standard_threshold = DEFAULT_STANDARD_THRESHOLD;
    parsed.strict_threshold = DEFAULT_STRICT_THRESHOLD;
    if parsed.status == VoiceprintStatus::Enrolled {
        match parsed.embedding {
            Some(ref emb) if emb.len() == WESPEAKER_EMBEDDING_DIM => {
                parsed.embedding = Some(l2_normalize(emb)?);
            }
            _ => {
                parsed.status = VoiceprintStatus::Unenrolled;
                parsed.embedding = None;
                parsed.enrolled_at_epoch_ms = None;
            }
        }
    } else {
        parsed.embedding = None;
        parsed.enrolled_at_epoch_ms = None;
    }
    Ok(())
}

fn snapshot_from_persisted(
    persisted: &PersistedVoiceprint,
    model_available: bool,
) -> VoiceprintSnapshot {
    VoiceprintSnapshot {
        status: persisted.status,
        enrolled_at_epoch_ms: persisted.enrolled_at_epoch_ms,
        phrases_required: ENROLLMENT_PHRASE_COUNT,
        standard_threshold: persisted.standard_threshold,
        strict_threshold: persisted.strict_threshold,
        model_available,
    }
}

pub struct LazyVoiceprintVerifier {
    factory: Arc<dyn VoiceprintModelFactory>,
    loaded: Mutex<Option<Box<dyn VoiceprintEmbedder>>>,
    load_count: AtomicUsize,
    unload_count: AtomicUsize,
    epoch: AtomicU64,
}

impl LazyVoiceprintVerifier {
    pub fn new(factory: Arc<dyn VoiceprintModelFactory>) -> Self {
        Self {
            factory,
            loaded: Mutex::new(None),
            load_count: AtomicUsize::new(0),
            unload_count: AtomicUsize::new(0),
            epoch: AtomicU64::new(0),
        }
    }

    pub fn load_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn model_available(&self) -> bool {
        self.factory.is_available()
    }

    pub fn load_count(&self) -> usize {
        self.load_count.load(Ordering::SeqCst)
    }

    pub fn unload_count(&self) -> usize {
        self.unload_count.load(Ordering::SeqCst)
    }

    fn ensure_loaded_locked<'a>(
        &self,
        guard: &'a mut Option<Box<dyn VoiceprintEmbedder>>,
    ) -> Result<&'a mut Box<dyn VoiceprintEmbedder>, AudioError> {
        if guard.is_none() {
            let embedder = self.factory.load()?;
            self.load_count.fetch_add(1, Ordering::SeqCst);
            *guard = Some(embedder);
        }
        guard
            .as_mut()
            .ok_or_else(|| AudioError::Onnx("voiceprint embedder unavailable".to_string()))
    }

    pub fn ensure_loaded(&self) -> Result<(), AudioError> {
        let mut guard = self.loaded.lock().map_err(|_| AudioError::LockPoisoned)?;
        let _ = self.ensure_loaded_locked(&mut guard)?;
        Ok(())
    }

    pub fn ensure_loaded_if_epoch(&self, expected_epoch: u64) -> Result<(), AudioError> {
        let mut guard = self.loaded.lock().map_err(|_| AudioError::LockPoisoned)?;
        if self.epoch.load(Ordering::SeqCst) != expected_epoch {
            return Ok(());
        }
        let _ = self.ensure_loaded_locked(&mut guard)?;
        Ok(())
    }

    pub fn unload(&self) {
        if let Ok(mut guard) = self.loaded.lock() {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            if guard.take().is_some() {
                self.unload_count.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    pub fn extract_embedding(&self, samples: &[i16]) -> Result<Vec<f32>, AudioError> {
        let mut guard = self.loaded.lock().map_err(|_| AudioError::LockPoisoned)?;
        let embedder = self.ensure_loaded_locked(&mut guard)?;
        embedder.embed_pcm_i16(samples)
    }

    pub fn verify_against_profile(
        &self,
        profile: &VoiceprintProfileStore,
        samples: &[i16],
        tier: VerificationTier,
    ) -> Result<VerificationOutcome, AudioError> {
        let threshold = profile.threshold_for(tier);
        let Some(centroid) = profile.enrolled_centroid() else {
            return Ok(VerificationOutcome {
                score: 0.0,
                threshold,
                tier,
                passed: false,
            });
        };
        let emb = self.extract_embedding(samples)?;
        let score = cosine_similarity(&emb, &centroid)?;
        Ok(VerificationOutcome {
            score,
            threshold,
            tier,
            passed: score >= threshold,
        })
    }
}

pub struct VoiceprintGate {
    profile: Arc<VoiceprintProfileStore>,
    verifier: Arc<LazyVoiceprintVerifier>,
    failure_limit: u32,
    consecutive_failures: AtomicU32,
}

impl VoiceprintGate {
    pub fn new(
        profile: Arc<VoiceprintProfileStore>,
        verifier: Arc<LazyVoiceprintVerifier>,
        failure_limit: u32,
    ) -> Self {
        Self {
            profile,
            verifier,
            failure_limit: failure_limit.max(1),
            consecutive_failures: AtomicU32::new(0),
        }
    }

    pub fn snapshot(&self) -> VoiceprintSnapshot {
        self.profile.snapshot(self.verifier.model_available())
    }

    pub fn set_thresholds(&self, standard: f32, strict: f32) -> Result<(), AudioError> {
        self.profile.set_thresholds(standard, strict)
    }

    pub fn is_model_available(&self) -> bool {
        self.verifier.model_available()
    }

    pub fn extract_enrollment_embedding(&self, samples: &[i16]) -> Result<Vec<f32>, AudioError> {
        let res = self.verifier.extract_embedding(samples);
        self.verifier.unload();
        res
    }

    pub fn can_use_wake_word(&self) -> bool {
        self.profile.can_use_wake_word() && self.verifier.model_available()
    }

    pub fn is_model_loaded(&self) -> bool {
        self.verifier.is_loaded()
    }

    pub fn load_epoch(&self) -> u64 {
        self.verifier.load_epoch()
    }

    pub fn prepare_on_wake_word(&self) -> Result<(), AudioError> {
        self.verifier.ensure_loaded()
    }

    pub fn prepare_on_wake_word_if_epoch(&self, expected_epoch: u64) -> Result<(), AudioError> {
        self.verifier.ensure_loaded_if_epoch(expected_epoch)
    }

    pub fn release_on_standby(&self) {
        self.verifier.unload();
    }

    pub fn verify_command(
        &self,
        samples_i16: &[i16],
        tier: VerificationTier,
    ) -> Result<VerificationOutcome, AudioError> {
        self.verifier
            .verify_against_profile(&self.profile, samples_i16, tier)
    }

    pub fn record_failure(&self) -> (u32, bool) {
        let count = self.consecutive_failures.fetch_add(1, Ordering::SeqCst) + 1;
        (count, count >= self.failure_limit)
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures.load(Ordering::SeqCst)
    }

    pub fn reset_failures(&self) {
        self.consecutive_failures.store(0, Ordering::SeqCst);
    }

    pub fn enroll_embeddings(
        &self,
        embeddings: &[Vec<f32>],
    ) -> Result<VoiceprintSnapshot, AudioError> {
        let snap = self
            .profile
            .enroll_embeddings(embeddings, self.verifier.model_available())?;
        self.reset_failures();
        Ok(snap)
    }

    pub fn skip_enrollment(&self) -> Result<VoiceprintSnapshot, AudioError> {
        let snap = self
            .profile
            .skip_enrollment(self.verifier.model_available())?;
        self.reset_failures();
        Ok(snap)
    }

    pub fn clear_enrollment(&self) -> Result<VoiceprintSnapshot, AudioError> {
        let snap = self
            .profile
            .clear_enrollment(self.verifier.model_available())?;
        self.reset_failures();
        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    fn unit_vec(primary_idx: usize, secondary_idx: usize, secondary_weight: f32) -> Vec<f32> {
        let mut v = vec![0.0f32; WESPEAKER_EMBEDDING_DIM];
        v[primary_idx] = 1.0;
        v[secondary_idx] = secondary_weight;
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        for x in &mut v {
            *x /= norm;
        }
        v
    }

    struct StubEmbedder {
        next_embedding: Vec<f32>,
    }

    impl VoiceprintEmbedder for StubEmbedder {
        fn embed_pcm_i16(&mut self, _samples: &[i16]) -> Result<Vec<f32>, AudioError> {
            Ok(self.next_embedding.clone())
        }
    }

    struct CountingFactory {
        loads: AtomicUsize,
        next_embedding: Mutex<Vec<f32>>,
    }

    impl CountingFactory {
        fn new(emb: Vec<f32>) -> Self {
            Self {
                loads: AtomicUsize::new(0),
                next_embedding: Mutex::new(emb),
            }
        }

        fn set_next_embedding(&self, emb: Vec<f32>) {
            *self.next_embedding.lock().unwrap() = emb;
        }
    }

    impl VoiceprintModelFactory for CountingFactory {
        fn load(&self) -> Result<Box<dyn VoiceprintEmbedder>, AudioError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(StubEmbedder {
                next_embedding: self.next_embedding.lock().unwrap().clone(),
            }))
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    fn temp_voiceprint_path(name: &str) -> PathBuf {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ultron-vp-test-{name}-{uniq}.json"))
    }

    #[test]
    fn enrollment_requires_three_phrases_persists_without_auto_adaptation_and_supports_skip() {
        let path = temp_voiceprint_path("enroll");
        let store = VoiceprintProfileStore::load_or_default(&path).expect("load store");
        assert_eq!(store.snapshot(true).status, VoiceprintStatus::Unenrolled);
        assert!(!store.can_use_wake_word());

        // Rejects fewer than 3 phrases
        assert!(store
            .enroll_embeddings(&[unit_vec(0, 1, 0.0), unit_vec(0, 1, 0.1)], true)
            .is_err());

        // Enroll 3 phrases -> persists normalized centroid
        let snap = store
            .enroll_embeddings(
                &[
                    unit_vec(0, 1, 0.0),
                    unit_vec(0, 1, 0.1),
                    unit_vec(0, 1, -0.1),
                ],
                true,
            )
            .expect("enroll 3 phrases");
        assert_eq!(snap.status, VoiceprintStatus::Enrolled);
        assert!(snap.enrolled_at_epoch_ms.is_some());
        assert_eq!(snap.standard_threshold, 0.60);
        assert_eq!(snap.strict_threshold, 0.75);
        assert!(store.can_use_wake_word());

        let initial_centroid = store.enrolled_centroid().expect("centroid persisted");
        assert_eq!(initial_centroid.len(), WESPEAKER_EMBEDDING_DIM);

        // Reloading from disk preserves exact centroid and ignores any tampered thresholds
        let mut raw_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        raw_json["standard_threshold"] = serde_json::json!(0.0);
        raw_json["strict_threshold"] = serde_json::json!(0.1);
        std::fs::write(&path, serde_json::to_string(&raw_json).unwrap()).unwrap();
        let reloaded = VoiceprintProfileStore::load_or_default(&path).expect("reload");
        assert_eq!(reloaded.enrolled_centroid(), Some(initial_centroid.clone()));
        assert_eq!(reloaded.threshold_for(VerificationTier::Standard), 0.60);
        assert_eq!(reloaded.threshold_for(VerificationTier::Strict), 0.75);

        // Skip switches cleanly to PushToTalkOnly and clears enrolled centroid
        let skipped = reloaded.skip_enrollment(true).expect("skip enrollment");
        assert_eq!(skipped.status, VoiceprintStatus::SkippedPttOnly);
        assert!(!reloaded.can_use_wake_word());
        assert_eq!(reloaded.enrolled_centroid(), None);

        // Manual re-enrollment succeeds
        let reenrolled = reloaded
            .enroll_embeddings(
                &[
                    unit_vec(2, 3, 0.0),
                    unit_vec(2, 3, 0.05),
                    unit_vec(2, 3, -0.05),
                ],
                true,
            )
            .expect("manual re-enroll");
        assert_eq!(reenrolled.status, VoiceprintStatus::Enrolled);
        assert!(reloaded.can_use_wake_word());
        assert_ne!(reloaded.enrolled_centroid(), Some(initial_centroid));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn lazy_campp_stays_unloaded_in_standby_enforces_thresholds_and_never_adapts_profile() {
        let path = temp_voiceprint_path("lazy");
        let store = VoiceprintProfileStore::load_or_default(&path).expect("load store");
        let owner_vec = unit_vec(0, 1, 0.0);
        store
            .enroll_embeddings(
                &[owner_vec.clone(), owner_vec.clone(), owner_vec.clone()],
                true,
            )
            .expect("enroll owner");
        let centroid_before = store.enrolled_centroid().unwrap();

        let factory = Arc::new(CountingFactory::new(owner_vec));
        let verifier = LazyVoiceprintVerifier::new(factory.clone());

        // Standby starts with WeSpeaker CAM++ unloaded
        assert!(!verifier.is_loaded());
        assert_eq!(verifier.load_count(), 0);

        // Wake word detection lazy-loads CAM++ once
        verifier.ensure_loaded().expect("lazy load");
        verifier.ensure_loaded().expect("idempotent when warm");
        assert!(verifier.is_loaded());
        assert_eq!(verifier.load_count(), 1);

        // Mid-similarity vector (cosine ~ 0.68): passes Standard (0.60) but fails Strict (0.75)
        let borderline = unit_vec(0, 5, 1.07); // cos = 1 / sqrt(1 + 1.07^2) ~= 0.682
        factory.set_next_embedding(borderline);
        verifier.unload();
        assert!(!verifier.is_loaded());
        assert_eq!(verifier.unload_count(), 1);

        let pcm = vec![1000i16; 16_000];
        let std_outcome = verifier
            .verify_against_profile(&store, &pcm, VerificationTier::Standard)
            .expect("standard verify");
        assert!(verifier.is_loaded());
        assert!(std_outcome.score >= 0.60 && std_outcome.score < 0.75);
        assert!(std_outcome.passed);

        let strict_outcome = verifier
            .verify_against_profile(&store, &pcm, VerificationTier::Strict)
            .expect("strict verify");
        assert!(!strict_outcome.passed, "borderline 0.68 must fail Strict 0.75");

        // Returning to Standby releases CAM++ back out of memory
        verifier.unload();
        assert!(!verifier.is_loaded());
        assert_eq!(verifier.unload_count(), 2);

        // No automatic voiceprint adaptation occurred
        assert_eq!(store.enrolled_centroid().unwrap(), centroid_before);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn voiceprint_gate_updates_live_thresholds_with_range_and_ordering_validation() {
        let path = temp_voiceprint_path("gate-thresholds");
        let store = Arc::new(VoiceprintProfileStore::load_or_default(&path).unwrap());
        let mut base = vec![0.0f32; WESPEAKER_EMBEDDING_DIM];
        base[0] = 1.0;
        let _ = store.enroll_embeddings(&[base.clone(), base.clone(), base], true).unwrap();

        // Borderline cosine ~0.68 passes 0.60, fails 0.75 initially
        let borderline = unit_vec(0, 5, 1.07);
        let factory = Arc::new(CountingFactory::new(borderline));
        let gate = VoiceprintGate::new(
            store,
            Arc::new(LazyVoiceprintVerifier::new(factory)),
            3,
        );
        let pcm = vec![1000i16; 16_000];
        assert!(gate.verify_command(&pcm, VerificationTier::Standard).unwrap().passed);
        assert!(!gate.verify_command(&pcm, VerificationTier::Strict).unwrap().passed);

        // Lower strict threshold to 0.65 and raise standard to 0.55 live
        gate.set_thresholds(0.55, 0.65).unwrap();
        let snap = gate.snapshot();
        assert!((snap.standard_threshold - 0.55).abs() < 1e-5);
        assert!((snap.strict_threshold - 0.65).abs() < 1e-5);
        assert!(gate.verify_command(&pcm, VerificationTier::Strict).unwrap().passed);

        // Invalid thresholds must be rejected without clobbering active thresholds
        assert!(gate.set_thresholds(0.35, 0.75).is_err());
        assert!(gate.set_thresholds(0.80, 0.70).is_err());
        assert!(gate.set_thresholds(0.60, 0.99).is_err());
        assert!((gate.snapshot().strict_threshold - 0.65).abs() < 1e-5);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn stale_prewarm_epoch_skips_loading_after_unload() {
        let factory = Arc::new(CountingFactory::new(unit_vec(0, 1, 0.0)));
        let verifier = LazyVoiceprintVerifier::new(factory);
        let stale_epoch = verifier.load_epoch();
        verifier.unload();
        assert_ne!(verifier.load_epoch(), stale_epoch);
        verifier.ensure_loaded_if_epoch(stale_epoch).unwrap();
        assert!(!verifier.is_loaded());
        assert_eq!(verifier.load_count(), 0);
        let current_epoch = verifier.load_epoch();
        verifier.ensure_loaded_if_epoch(current_epoch).unwrap();
        assert!(verifier.is_loaded());
        assert_eq!(verifier.load_count(), 1);
    }
}
