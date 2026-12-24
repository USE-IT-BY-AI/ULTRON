from pathlib import Path

from app.speech.piper_tts import resolve_voices_dir


def test_resolve_voices_dir_supports_bundled_resources_sidecar_layout(
    tmp_path: Path, monkeypatch
) -> None:
    monkeypatch.delenv("ULTRON_PIPER_VOICES_DIR", raising=False)
    app_contents = tmp_path / "ULTRON.app" / "Contents"
    sidecar_root = app_contents / "Resources" / "sidecar"
    voices_dir = app_contents / "Resources" / "voices"
    voices_dir.mkdir(parents=True)
    sidecar_root.mkdir(parents=True)

    assert resolve_voices_dir(sidecar_root=sidecar_root) == voices_dir


def test_resolve_voices_dir_falls_back_to_dev_voices_dir(
    tmp_path: Path, monkeypatch
) -> None:
    monkeypatch.delenv("ULTRON_PIPER_VOICES_DIR", raising=False)
    sidecar_root = tmp_path / "repo" / "sidecar"
    sidecar_root.mkdir(parents=True)

    assert resolve_voices_dir(sidecar_root=sidecar_root) == sidecar_root / "voices"


def test_pinned_download_scripts_use_immutable_https_urls_and_sha256(
    tmp_path: Path, monkeypatch
) -> None:
    import hashlib
    import io
    import re
    import sys
    import pytest

    scripts_dir = Path(__file__).resolve().parents[1] / "scripts"
    if str(scripts_dir) not in sys.path:
        sys.path.insert(0, str(scripts_dir))
    import download_piper_voices as dpv
    import download_standby_models as dsm

    hex64 = re.compile(r"^[0-9a-f]{64}$")
    for url in (dsm.SILERO_VAD_16K_URL, dsm.WESPEAKER_CAMPP_URL):
        assert url.startswith("https://")
        assert "/master/" not in url and "/main/" not in url
    assert hex64.match(dsm.SILERO_VAD_16K_SHA256)
    assert hex64.match(dsm.WESPEAKER_CAMPP_SHA256)

    for voice_files in dpv.STARTER_VOICES.values():
        for url, sha in voice_files:
            assert url.startswith("https://")
            assert "/master/" not in url and "/main/" not in url
            assert hex64.match(sha)

    # Reject non-HTTPS download URL
    with pytest.raises(ValueError, match="non-HTTPS"):
        dpv.download_verified_https_file("http://example.com/model.onnx", tmp_path / "m.onnx", "0" * 64)

    # Verify atomic .tmp write + SHA-256 mismatch cleanup
    payload = b"hello-onnx-bytes"
    good_sha = hashlib.sha256(payload).hexdigest()

    class _FakeResp(io.BytesIO):
        def __enter__(self):
            return self
        def __exit__(self, *args):
            self.close()

    class _FakeOpener:
        def open(self, *_a, **_kw):
            return _FakeResp(payload)

    monkeypatch.setattr(dpv, "build_opener", lambda *_a, **_kw: _FakeOpener())
    with pytest.raises(ValueError, match="non-HTTPS redirect"):
        dpv._HttpsOnlyRedirectHandler().redirect_request(
            None, None, 302, "Found", {}, "http://example.com/downgrade.onnx"
        )
    dest = tmp_path / "ok.onnx"
    dpv.download_verified_https_file("https://example.com/ok.onnx", dest, good_sha)
    assert dest.read_bytes() == payload
    assert not (tmp_path / "ok.onnx.tmp").exists()

    bad_dest = tmp_path / "bad.onnx"
    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        dpv.download_verified_https_file("https://example.com/bad.onnx", bad_dest, "f" * 64)
    assert not bad_dest.exists()
    assert not (tmp_path / "bad.onnx.tmp").exists()
