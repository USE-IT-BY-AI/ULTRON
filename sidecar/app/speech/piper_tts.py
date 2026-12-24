import asyncio
from collections.abc import Callable
import io
import os
from pathlib import Path
import threading
import wave

from app.speech.config import SpeechError, SynthesizedAudio
from app.speech.language import normalize_language_code
from app.speech.wav_utils import WavAudioClip, read_wav_metadata

STARTER_EN_VOICE = "en_US-lessac-medium"
STARTER_AR_VOICE = "ar_JO-kareem-medium"

PiperSynthesizerFn = Callable[[str, str], WavAudioClip]


def select_piper_voice(language: str) -> str:
    normalized = normalize_language_code(language)
    if normalized == "ar":
        return STARTER_AR_VOICE
    return STARTER_EN_VOICE


def resolve_voices_dir(
    explicit: Path | None = None,
    *,
    sidecar_root: Path | None = None,
) -> Path:
    if explicit is not None:
        return explicit

    env_dir = os.environ.get("ULTRON_PIPER_VOICES_DIR", "").strip()
    if env_dir:
        return Path(env_dir)

    root = sidecar_root if sidecar_root is not None else Path(__file__).resolve().parents[2]
    # Canonical bundled layout: ULTRON.app/Contents/Resources/sidecar -> .../Resources/voices
    bundled_voices = root.parent / "voices"
    if bundled_voices.exists():
        return bundled_voices

    return root / "voices"


class PiperLocalTts:
    """Offline Piper TTS synthesizer with Arabic tashkeel and lazy voice loading."""

    def __init__(
        self,
        *,
        voices_dir: Path | None = None,
        synthesizer: PiperSynthesizerFn | None = None,
    ) -> None:
        self._voices_dir = voices_dir
        self._synthesizer = synthesizer
        self._voice_cache: dict[str, object] = {}
        self._voice_locks: dict[str, threading.Lock] = {}
        self._lock = threading.Lock()

    def _get_voice_lock(self, voice_name: str) -> threading.Lock:
        with self._lock:
            lock = self._voice_locks.get(voice_name)
            if lock is None:
                lock = threading.Lock()
                self._voice_locks[voice_name] = lock
            return lock

    def _load_voice(self, voice_name: str) -> object:
        with self._lock:
            cached = self._voice_cache.get(voice_name)
            if cached is not None:
                return cached

            voices_root = resolve_voices_dir(self._voices_dir)
            model_path = voices_root / f"{voice_name}.onnx"
            config_path = voices_root / f"{voice_name}.onnx.json"
            if not model_path.exists() or not config_path.exists():
                raise SpeechError(
                    "tts_error",
                    f"Piper voice files '{voice_name}.onnx(.json)' not found in {voices_root}. "
                    "Run sidecar/scripts/download_piper_voices.py to download starter voices.",
                )

            # Lazy import preserves zero ONNX/Piper startup on Standby and text-only commands.
            from piper_tts.voice import PiperVoice

            try:
                voice = PiperVoice.load(model_path, config_path=config_path)
            except Exception as exc:
                raise SpeechError(
                    "tts_error",
                    f"Failed to load Piper voice '{voice_name}': {exc}",
                ) from exc
            voice.use_tashkeel = True
            self._voice_cache[voice_name] = voice
            return voice

    def _synthesize_sync(self, text: str, voice_name: str) -> WavAudioClip:
        voice_lock = self._get_voice_lock(voice_name)
        with voice_lock:
            if self._synthesizer is not None:
                return self._synthesizer(text, voice_name)

            voice = self._load_voice(voice_name)
            buf = io.BytesIO()
            with wave.open(buf, "wb") as wav_file:
                voice.synthesize_wav(text, wav_file)  # type: ignore[attr-defined]
            wav_bytes = buf.getvalue()
            sample_rate, channels = read_wav_metadata(
                wav_bytes, error_message="Piper synthesis produced invalid WAV output."
            )
            return WavAudioClip(
                wav_bytes=wav_bytes,
                sample_rate=sample_rate,
                channels=channels,
            )

    async def synthesize(
        self,
        text: str,
        *,
        language: str,
        fallback_used: bool = False,
    ) -> SynthesizedAudio:
        normalized_lang = normalize_language_code(language) or "en"
        voice_name = select_piper_voice(normalized_lang)
        clip = await asyncio.to_thread(self._synthesize_sync, text, voice_name)
        return SynthesizedAudio(
            wav_bytes=clip.wav_bytes,
            sample_rate=clip.sample_rate,
            channels=clip.channels,
            language=normalized_lang,
            engine="piper",
            voice_id=voice_name,
            fallback_used=fallback_used,
        )
