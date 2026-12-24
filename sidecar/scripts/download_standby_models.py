"""Download/export GPL-3.0-compatible Standby ONNX models for ULTRON."""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

_SCRIPTS_DIR = Path(__file__).resolve().parent
if str(_SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPTS_DIR))

from download_piper_voices import download_verified_https_file, verify_existing_sha256  # noqa: E402

# Pinned immutable Hugging Face commit SHAs and SHA-256 digests (MIT / Apache-2.0).
SILERO_VAD_16K_URL = (
    "https://huggingface.co/onnx-community/silero-vad/resolve/"
    "e71cae966052b992a7eca6b17738916ce0eca4ec/onnx/model.onnx"
)
SILERO_VAD_16K_SHA256 = (
    "a4a068cd6cf1ea8355b84327595838ca748ec29a25bc91fc82e6c299ccdc5808"
)
WESPEAKER_CAMPP_URL = (
    "https://huggingface.co/Wespeaker/wespeaker-voxceleb-campplus/resolve/"
    "acf623ad8ca746e50baa432255cf8fc57c669c45/voxceleb_CAM%2B%2B.onnx"
)
WESPEAKER_CAMPP_SHA256 = (
    "b50810498b5bcf5773d086f6993d344476bd0c88b566a41e8d801aaf8461efad"
)
GOOGLE_SPEECH_EMBEDDING_TFHUB = "https://tfhub.dev/google/speech_embedding/1"


def download_silero_vad(target_dir: Path) -> Path:
    target_dir.mkdir(parents=True, exist_ok=True)
    vad_path = target_dir / "silero_vad_16k_op15.onnx"
    if not vad_path.exists() or not verify_existing_sha256(vad_path, SILERO_VAD_16K_SHA256):
        print("Downloading silero_vad_16k_op15.onnx (MIT)...")
        download_verified_https_file(SILERO_VAD_16K_URL, vad_path, SILERO_VAD_16K_SHA256)
    return vad_path


def download_wespeaker_campp(target_dir: Path) -> Path:
    target_dir.mkdir(parents=True, exist_ok=True)
    campp_path = target_dir / "voxceleb_CAM++.onnx"
    if not campp_path.exists() or not verify_existing_sha256(campp_path, WESPEAKER_CAMPP_SHA256):
        print("Downloading voxceleb_CAM++.onnx (Apache-2.0)...")
        download_verified_https_file(WESPEAKER_CAMPP_URL, campp_path, WESPEAKER_CAMPP_SHA256)
    return campp_path


def export_google_speech_embedding(target_dir: Path) -> Path | None:
    """Export Google's Apache-2.0 TFHub speech_embedding module to ONNX if TF/tf2onnx are installed."""
    target_dir.mkdir(parents=True, exist_ok=True)
    out_path = target_dir / "speech_embedding.onnx"
    if out_path.exists():
        return out_path
    try:
        import subprocess
        import tempfile
        import tensorflow_hub as hub  # type: ignore[import-not-found]
    except ImportError:
        print(
            "Skipping speech_embedding.onnx export (requires optional tensorflow + tensorflow_hub + tf2onnx); "
            f"source module is Apache-2.0 at {GOOGLE_SPEECH_EMBEDDING_TFHUB}"
        )
        return None

    with tempfile.TemporaryDirectory() as tmpdir:
        saved_dir = Path(tmpdir) / "speech_embedding_savedmodel"
        module = hub.load(GOOGLE_SPEECH_EMBEDDING_TFHUB)
        import tensorflow as tf  # type: ignore[import-not-found]

        tf.saved_model.save(module, str(saved_dir))
        subprocess.run(
            [
                "python3",
                "-m",
                "tf2onnx.convert",
                "--saved-model",
                str(saved_dir),
                "--output",
                str(out_path),
                "--opset",
                "13",
            ],
            check=True,
        )
    return out_path


def main() -> None:
    default_dir = Path(__file__).resolve().parents[2] / "assets" / "models"
    parser = argparse.ArgumentParser(description="Provision GPL-clean Standby ONNX models")
    parser.add_argument("--dest", type=Path, default=default_dir)
    parser.add_argument(
        "--export-speech-embedding",
        action="store_true",
        help="Export Google's Apache-2.0 speech_embedding TFHub module to ONNX",
    )
    args = parser.parse_args()
    download_silero_vad(args.dest)
    download_wespeaker_campp(args.dest)
    if args.export_speech_embedding:
        export_google_speech_embedding(args.dest)


if __name__ == "__main__":
    main()
