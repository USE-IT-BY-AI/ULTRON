# ULTRON Standby ONNX Models (`GPL-3.0-only` Clean)

Place the local ONNX models here (ignored by git via `.gitignore`):

1. `silero_vad_16k_op15.onnx` (or `silero_vad.onnx`) — Silero VAD v5 (`MIT` license)
2. `speech_embedding.onnx` — Exported from Google's TFHub `speech_embedding` module (`Apache-2.0` license)
3. `ultron_wakeword.onnx` — Custom `"ULTRON"` working-codename wake-word classifier trained without `CC BY-NC-SA` datasets (the final production Wake Word classifier will be retrained once the final commercial name is locked; see `GLOSSARY.md`)
4. `voxceleb_CAM++.onnx` — WeSpeaker CAM++ speaker verification model (`Apache-2.0` license)

Note: OpenWakeWord's Stage 1 `melspectrogram` is implemented in pure Rust (`realfft`, `MIT` license) so OpenWakeWord's license-ambiguous `melspectrogram.onnx` and `embedding_model.onnx` release files—as well as any `CC BY-NC-SA` wake models—are intentionally rejected at load time. WeSpeaker CAM++ runs lazily via pure-Rust `kaldi-fbank` (`Apache-2.0`, Hamming window + per-Command CMN).

Run `uv run python sidecar/scripts/download_standby_models.py` (or `python3 sidecar/scripts/download_standby_models.py`) to fetch `silero_vad_16k_op15.onnx` (`MIT`) and `voxceleb_CAM++.onnx` (`Apache-2.0`).
