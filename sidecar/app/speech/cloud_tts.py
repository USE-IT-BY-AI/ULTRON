from urllib.parse import quote

from app.speech.config import (
    RuntimeTtsConfig,
    SpeechError,
    SynthesizedAudio,
)
from app.speech.http_utils import post_no_retry, resolve_endpoint_url, sanitize_secret
from app.speech.wav_utils import has_wav_header, pcm16_to_wav_bytes, read_wav_metadata

_DEFAULT_OPENAI_TTS_URL = "https://api.openai.com/v1/audio/speech"
_DEFAULT_ELEVENLABS_BASE_URL = "https://api.elevenlabs.io/v1"
_DEFAULT_ELEVENLABS_VOICE = "21m00Tcm4TlvDq8ikWAM"
_ELEVENLABS_PCM_SAMPLE_RATE = 22_050


def _resolve_cloud_voice(configured_voice: str, fallback_default: str) -> str:
    trimmed = configured_voice.strip()
    if trimmed.lower() in {"", "auto", "default"}:
        return fallback_default
    return trimmed


class CloudTtsClient:
    """Optional BYOK Cloud TTS client (OpenAI TTS / ElevenLabs) with zero retries."""

    def __init__(self, *, timeout_seconds: float = 20.0) -> None:
        self._timeout = timeout_seconds

    async def synthesize(
        self,
        text: str,
        *,
        language: str,
        config: RuntimeTtsConfig,
    ) -> SynthesizedAudio:
        if config.provider not in {"openai_tts", "elevenlabs"}:
            raise SpeechError("tts_error", f"Unsupported Cloud TTS provider: {config.provider}")
        if not config.api_key:
            raise SpeechError(
                "tts_error", f"No API key configured for Cloud TTS '{config.provider}'."
            )

        if config.provider == "openai_tts":
            return await self._synthesize_openai(text, language=language, config=config)
        return await self._synthesize_elevenlabs(text, language=language, config=config)

    async def _post_audio(
        self,
        url: str,
        headers: dict[str, str],
        body: dict[str, object],
        api_key: str,
    ) -> bytes:
        response = await post_no_retry(
            url,
            headers=headers,
            timeout_seconds=self._timeout,
            api_key=api_key,
            network_error_code="tts_error",
            json_body=body,
        )
        if response.status_code >= 400:
            raise SpeechError(
                "tts_error",
                sanitize_secret(
                    f"Cloud TTS HTTP {response.status_code}: {response.text}",
                    api_key,
                ),
            )
        if not response.content:
            raise SpeechError("tts_error", "Cloud TTS returned empty audio.")
        return response.content

    async def _synthesize_openai(
        self,
        text: str,
        *,
        language: str,
        config: RuntimeTtsConfig,
    ) -> SynthesizedAudio:
        assert config.api_key is not None
        url = resolve_endpoint_url(
            config.base_url,
            _DEFAULT_OPENAI_TTS_URL,
            suffix="/audio/speech",
            error_code="tts_error",
            label="OpenAI TTS",
        )
        voice = _resolve_cloud_voice(config.voice, "alloy")
        model = config.model or "tts-1"
        wav_bytes = await self._post_audio(
            url,
            headers={"Authorization": f"Bearer {config.api_key}"},
            body={
                "model": model,
                "voice": voice,
                "input": text,
                "response_format": "wav",
            },
            api_key=config.api_key,
        )
        sample_rate, channels = read_wav_metadata(wav_bytes)
        return SynthesizedAudio(
            wav_bytes=wav_bytes,
            sample_rate=sample_rate,
            channels=channels,
            language=language,
            engine="openai_tts",
            voice_id=voice,
            fallback_used=False,
        )

    async def _synthesize_elevenlabs(
        self,
        text: str,
        *,
        language: str,
        config: RuntimeTtsConfig,
    ) -> SynthesizedAudio:
        assert config.api_key is not None
        voice_id = _resolve_cloud_voice(config.voice, _DEFAULT_ELEVENLABS_VOICE).strip()
        if not voice_id:
            raise SpeechError("tts_error", "ElevenLabs voice ID cannot be empty.")
        encoded_voice_id = quote(voice_id, safe="")
        root = resolve_endpoint_url(
            config.base_url,
            _DEFAULT_ELEVENLABS_BASE_URL,
            error_code="tts_error",
            label="ElevenLabs",
        )
        url = f"{root}/text-to-speech/{encoded_voice_id}?output_format=pcm_{_ELEVENLABS_PCM_SAMPLE_RATE}"
        model_id = config.model or "eleven_multilingual_v2"
        raw_audio = await self._post_audio(
            url,
            headers={"xi-api-key": config.api_key},
            body={"text": text, "model_id": model_id},
            api_key=config.api_key,
        )

        if has_wav_header(raw_audio):
            wav_bytes = raw_audio
            sample_rate, channels = read_wav_metadata(wav_bytes)
        else:
            sample_rate = _ELEVENLABS_PCM_SAMPLE_RATE
            channels = 1
            wav_bytes = pcm16_to_wav_bytes(
                raw_audio, sample_rate=sample_rate, channels=channels
            )

        return SynthesizedAudio(
            wav_bytes=wav_bytes,
            sample_rate=sample_rate,
            channels=channels,
            language=language,
            engine="elevenlabs",
            voice_id=voice_id,
            fallback_used=False,
        )
