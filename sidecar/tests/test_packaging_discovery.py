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


def test_resolve_voices_dir_supports_bundled_helpers_sidecar_layout(
    tmp_path: Path, monkeypatch
) -> None:
    monkeypatch.delenv("ULTRON_PIPER_VOICES_DIR", raising=False)
    app_contents = tmp_path / "ULTRON.app" / "Contents"
    sidecar_root = app_contents / "Helpers" / "sidecar"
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
