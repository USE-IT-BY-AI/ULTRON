from dataclasses import dataclass
import io
import wave

from app.speech.config import (
    RuntimeSttConfig,
    SpeechError,
    SUPPORTED_STT_PROVIDERS,
    post_no_retry,
    resolve_endpoint_url,
    sanitize_secret,
)
from app.speech.language import normalize_language_code

EXPECTED_SAMPLE_RATE = 16_000
EXPECTED_CHANNELS = 1

_DEFAULT_STT_ENDPOINTS: dict[str, str] = {
    "groq": "https://api.groq.com/openai/v1/audio/transcriptions",
    "openai": "https://api.openai.com/v1/audio/transcriptions",
}


def pcm16_to_wav_bytes(
    pcm_s16le: bytes,
    *,
    sample_rate: int = EXPECTED_SAMPLE_RATE,
    channels: int = EXPECTED_CHANNELS,
) -> bytes:
    if not pcm_s16le:
        raise SpeechError("stt_empty_audio", "Audio command stream is empty.")
    if len(pcm_s16le) % 2 != 0:
        raise SpeechError(
            "stt_provider_error",
            "PCM16 audio buffer length must be a multiple of 2 bytes.",
        )
    if sample_rate <= 0 or channels not in (1, 2):
        raise SpeechError("stt_provider_error", "Invalid WAV parameters.")

    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setnchannels(channels)
        wav.setsampwidth(2)
        wav.setframerate(sample_rate)
        wav.writeframes(pcm_s16le)
    return buf.getvalue()


@dataclass(frozen=True)
class TranscriptResult:
    text: str
    language: str | None = None


def _classify_http_status(status_code: int, body: str, api_key: str) -> SpeechError:
    detail = sanitize_secret(f"HTTP {status_code}: {body}".strip(), api_key)
    if status_code in (401, 403):
        return SpeechError("stt_auth_failed", detail)
    if status_code == 429:
        return SpeechError("stt_rate_limited", detail)
    if status_code >= 500:
        return SpeechError("stt_network_error", detail)
    return SpeechError("stt_provider_error", detail)


class BatchWhisperSttClient:
    """Batch Cloud STT adapter targeting Whisper-large-v3-turbo (Groq / OpenAI)."""

    def __init__(self, *, timeout_seconds: float = 30.0) -> None:
        self._timeout = timeout_seconds

    async def transcribe(
        self,
        pcm_s16le: bytes,
        config: RuntimeSttConfig,
        *,
        sample_rate: int = EXPECTED_SAMPLE_RATE,
        channels: int = EXPECTED_CHANNELS,
    ) -> TranscriptResult:
        if sample_rate != EXPECTED_SAMPLE_RATE or channels != EXPECTED_CHANNELS:
            raise SpeechError(
                "stt_provider_error",
                f"Expected 16 kHz mono audio, got {sample_rate} Hz / {channels} ch.",
            )
        if config.provider not in SUPPORTED_STT_PROVIDERS:
            raise SpeechError(
                "stt_not_configured",
                f"Unsupported STT provider: {config.provider}",
            )
        endpoint = resolve_endpoint_url(
            config.base_url,
            _DEFAULT_STT_ENDPOINTS[config.provider],
            suffix="/audio/transcriptions",
            error_code="stt_not_configured",
            label="Cloud STT provider",
        )
        if not config.api_key:
            raise SpeechError(
                "stt_not_configured",
                f"No API key configured for STT provider '{config.provider}'.",
            )

        wav_bytes = pcm16_to_wav_bytes(
            pcm_s16le, sample_rate=sample_rate, channels=channels
        )

        # Omit `language` so Whisper preserves multilingual and Arabic/English code-switching.
        response = await post_no_retry(
            endpoint,
            headers={"Authorization": f"Bearer {config.api_key}"},
            timeout_seconds=self._timeout,
            api_key=config.api_key,
            network_error_code="stt_network_error",
            data={"model": config.model, "response_format": "verbose_json"},
            files={"file": ("command.wav", wav_bytes, "audio/wav")},
        )

        if response.status_code >= 400:
            raise _classify_http_status(
                response.status_code, response.text, config.api_key
            )

        try:
            payload = response.json()
        except ValueError as exc:
            raise SpeechError(
                "stt_provider_error",
                f"Invalid STT JSON response: {exc}",
            ) from exc

        if not isinstance(payload, dict):
            raise SpeechError(
                "stt_provider_error", "STT response JSON must be an object."
            )

        transcript = str(payload.get("text") or "").strip()
        if not transcript:
            raise SpeechError(
                "stt_empty_audio", "Cloud STT returned an empty transcript."
            )

        raw_lang = payload.get("language")
        lang = normalize_language_code(raw_lang if isinstance(raw_lang, str) else None)
        return TranscriptResult(text=transcript, language=lang)
