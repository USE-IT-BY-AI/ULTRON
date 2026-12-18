import asyncio
import base64
import binascii

from app.speech.cloud_tts import CloudTtsClient
from app.speech.config import (
    RuntimeSttConfig,
    RuntimeTtsConfig,
    SpeechError,
    SynthesizedAudio,
)
from app.speech.piper_tts import PiperLocalTts
from app.speech.stt import BatchWhisperSttClient, TranscriptResult
from app.speech.wav_utils import EXPECTED_STT_CHANNELS, EXPECTED_STT_SAMPLE_RATE


class SpeechPipeline:
    """Coordinates batch Cloud STT and default offline Piper TTS with Cloud TTS fallback."""

    def __init__(
        self,
        stt_client: BatchWhisperSttClient | None = None,
        cloud_tts: CloudTtsClient | None = None,
        piper_tts: PiperLocalTts | None = None,
    ) -> None:
        self._stt = stt_client or BatchWhisperSttClient()
        self._cloud_tts = cloud_tts or CloudTtsClient()
        self._piper = piper_tts or PiperLocalTts()

    def decode_encoded_pcm16(
        self,
        audio_base64: str,
        *,
        encoding: str = "pcm_s16le",
    ) -> bytes:
        if encoding != "pcm_s16le":
            raise SpeechError("stt_provider_error", f"Unsupported audio encoding: {encoding}")
        try:
            return base64.b64decode(audio_base64.encode("ascii"), validate=True)
        except (UnicodeEncodeError, binascii.Error, ValueError) as exc:
            raise SpeechError(
                "stt_provider_error", f"Invalid base64 audio payload: {exc}"
            ) from exc

    async def transcribe_pcm16(
        self,
        pcm_bytes: bytes,
        config: RuntimeSttConfig,
        *,
        sample_rate: int = EXPECTED_STT_SAMPLE_RATE,
        channels: int = EXPECTED_STT_CHANNELS,
    ) -> TranscriptResult:
        return await self._stt.transcribe(
            pcm_bytes,
            config,
            sample_rate=sample_rate,
            channels=channels,
        )

    async def transcribe_encoded_audio(
        self,
        audio_base64: str,
        config: RuntimeSttConfig,
        *,
        encoding: str = "pcm_s16le",
        sample_rate: int = EXPECTED_STT_SAMPLE_RATE,
        channels: int = EXPECTED_STT_CHANNELS,
    ) -> TranscriptResult:
        pcm_bytes = self.decode_encoded_pcm16(audio_base64, encoding=encoding)
        return await self.transcribe_pcm16(
            pcm_bytes,
            config,
            sample_rate=sample_rate,
            channels=channels,
        )

    async def synthesize_reply(
        self,
        text: str,
        *,
        language: str,
        config: RuntimeTtsConfig | None = None,
        force_local_piper: bool = False,
    ) -> SynthesizedAudio:
        if force_local_piper or config is None or config.provider == "piper":
            return await self._piper.synthesize(
                text,
                language=language,
                fallback_used=False,
            )

        try:
            return await self._cloud_tts.synthesize(
                text,
                language=language,
                config=config,
            )
        except asyncio.CancelledError:
            raise
        except Exception:
            return await self._piper.synthesize(
                text,
                language=language,
                fallback_used=True,
            )
