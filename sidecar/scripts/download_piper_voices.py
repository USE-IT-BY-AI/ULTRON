"""Download starter English and Arabic MSA Piper ONNX voice models."""

from __future__ import annotations

import argparse
from pathlib import Path
from urllib.request import urlretrieve

BASE_URL = "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0"

STARTER_VOICES: dict[str, tuple[str, str]] = {
    "en_US-lessac-medium": (
        f"{BASE_URL}/en/en_US/lessac/medium/en_US-lessac-medium.onnx",
        f"{BASE_URL}/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json",
    ),
    "ar_JO-kareem-medium": (
        f"{BASE_URL}/ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx",
        f"{BASE_URL}/ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx.json",
    ),
}


def download_starter_voices(target_dir: Path) -> None:
    target_dir.mkdir(parents=True, exist_ok=True)
    for name, (onnx_url, json_url) in STARTER_VOICES.items():
        onnx_path = target_dir / f"{name}.onnx"
        json_path = target_dir / f"{name}.onnx.json"
        if not onnx_path.exists():
            print(f"Downloading {name}.onnx...")
            urlretrieve(onnx_url, onnx_path)
        if not json_path.exists():
            print(f"Downloading {name}.onnx.json...")
            urlretrieve(json_url, json_path)


def main() -> None:
    default_dir = Path(__file__).resolve().parents[1] / "voices"
    parser = argparse.ArgumentParser(description="Download starter Piper TTS voices")
    parser.add_argument("--dest", type=Path, default=default_dir)
    args = parser.parse_args()
    download_starter_voices(args.dest)


if __name__ == "__main__":
    main()
