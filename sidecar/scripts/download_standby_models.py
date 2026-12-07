"""Download GPL-3.0-compatible Silero VAD v5 ONNX model for ULTRON Standby."""

from __future__ import annotations

import argparse
from pathlib import Path
from urllib.request import urlretrieve

SILERO_VAD_16K_URL = (
    "https://raw.githubusercontent.com/snakers4/silero-vad/master/src/silero_vad/data/silero_vad_16k_op15.onnx"
)


def download_standby_models(target_dir: Path) -> None:
    target_dir.mkdir(parents=True, exist_ok=True)
    vad_path = target_dir / "silero_vad_16k_op15.onnx"
    if not vad_path.exists():
        print("Downloading silero_vad_16k_op15.onnx (MIT)...")
        urlretrieve(SILERO_VAD_16K_URL, vad_path)


def main() -> None:
    default_dir = Path(__file__).resolve().parents[2] / "assets" / "models"
    parser = argparse.ArgumentParser(description="Download GPL-clean Standby ONNX models")
    parser.add_argument("--dest", type=Path, default=default_dir)
    args = parser.parse_args()
    download_standby_models(args.dest)


if __name__ == "__main__":
    main()
