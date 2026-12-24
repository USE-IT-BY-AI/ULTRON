"""Download starter English and Arabic MSA Piper ONNX voice models."""

from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path

# Pinned immutable Hugging Face revision for rhasspy/piper-voices v1.0.0.
BASE_URL = "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0"
DOWNLOAD_TIMEOUT_SECONDS = 60

STARTER_VOICES: dict[str, tuple[tuple[str, str], tuple[str, str]]] = {
    "en_US-lessac-medium": (
        (
            f"{BASE_URL}/en/en_US/lessac/medium/en_US-lessac-medium.onnx",
            "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
        ),
        (
            f"{BASE_URL}/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json",
            "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0",
        ),
    ),
    "ar_JO-kareem-medium": (
        (
            f"{BASE_URL}/ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx",
            "9e95cab07b679da603bba17c4dec7ab3111320571964ee95c0379603c086491e",
        ),
        (
            f"{BASE_URL}/ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx.json",
            "ea6d9b9d9076dbdb6bf5c98c6a141ef154959d2359709b37855727964e7d6c4d",
        ),
    ),
}


from urllib.parse import urlparse
from urllib.request import HTTPRedirectHandler, build_opener


class _HttpsOnlyRedirectHandler(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):  # type: ignore[no-untyped-def]
        if urlparse(newurl).scheme.lower() != "https":
            raise ValueError(f"Refusing non-HTTPS redirect target: {newurl}")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def download_verified_https_file(
    url: str,
    dest: Path,
    expected_sha256: str,
    *,
    timeout_seconds: float = DOWNLOAD_TIMEOUT_SECONDS,
) -> Path:
    parsed = urlparse(url)
    if parsed.scheme.lower() != "https" or not parsed.netloc:
        raise ValueError(f"Refusing non-HTTPS download URL: {url}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = dest.with_name(f"{dest.name}.tmp")
    hasher = hashlib.sha256()
    opener = build_opener(_HttpsOnlyRedirectHandler())
    try:
        with opener.open(url, timeout=timeout_seconds) as response, tmp_path.open("wb") as fh:
            while True:
                chunk = response.read(64 * 1024)
                if not chunk:
                    break
                fh.write(chunk)
                hasher.update(chunk)
        actual = hasher.hexdigest().lower()
        expected = expected_sha256.strip().lower()
        if actual != expected:
            raise ValueError(
                f"SHA-256 mismatch for {dest.name}: expected {expected}, got {actual}"
            )
        os.replace(tmp_path, dest)
        return dest
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


def verify_existing_sha256(path: Path, expected_sha256: str) -> bool:
    hasher = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(64 * 1024)
            if not chunk:
                break
            hasher.update(chunk)
    return hasher.hexdigest().lower() == expected_sha256.strip().lower()


def download_starter_voices(target_dir: Path) -> None:
    target_dir.mkdir(parents=True, exist_ok=True)
    for name, ((onnx_url, onnx_sha), (json_url, json_sha)) in STARTER_VOICES.items():
        onnx_path = target_dir / f"{name}.onnx"
        json_path = target_dir / f"{name}.onnx.json"
        if not onnx_path.exists() or not verify_existing_sha256(onnx_path, onnx_sha):
            print(f"Downloading {name}.onnx...")
            download_verified_https_file(onnx_url, onnx_path, onnx_sha)
        if not json_path.exists() or not verify_existing_sha256(json_path, json_sha):
            print(f"Downloading {name}.onnx.json...")
            download_verified_https_file(json_url, json_path, json_sha)


def main() -> None:
    default_dir = Path(__file__).resolve().parents[1] / "voices"
    parser = argparse.ArgumentParser(description="Download starter Piper TTS voices")
    parser.add_argument("--dest", type=Path, default=default_dir)
    args = parser.parse_args()
    download_starter_voices(args.dest)


if __name__ == "__main__":
    main()
