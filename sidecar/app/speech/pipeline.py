import asyncio

from app.speech.cloud_tts import CloudTtsClient
from app.speech.config import (
    RuntimeSttConfig,
    RuntimeTtsConfig,
    SynthesizedAudio,
)
from app.speech.piper_tts import PiperLocalTts
from app.speech.stt import (
    EXPECTED_CHANNELS,
    EXPECTED_SAMPLE_RATE,
    BatchWhisperSttClient,
    TranscriptResult,
)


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

    async def transcribe_pcm(
        self,
        pcm_s16le: bytes,
        config: RuntimeSttConfig,
        *,
        sample_rate: int = EXPECTED_SAMPLE_RATE,
        channels: int = EXPECTED_CHANNELS,
    ) -> TranscriptResult:
        return await self._stt.transcribe(
            pcm_s16le,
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
