import base64
from dataclasses import dataclass, field
from typing import Literal, cast

SttProviderName = Literal["groq", "openai"]
TtsProviderName = Literal["piper", "openai_tts", "elevenlabs"]

SUPPORTED_STT_PROVIDERS = frozenset({"groq", "openai"})
SUPPORTED_TTS_PROVIDERS = frozenset({"piper", "openai_tts", "elevenlabs"})

DEFAULT_STT_MODEL = "whisper-large-v3-turbo"

SpeechErrorCode = Literal[
    "stt_not_configured",
    "stt_auth_failed",
    "stt_rate_limited",
    "stt_network_error",
    "stt_provider_error",
    "stt_empty_audio",
    "tts_error",
]


def _clean_optional_str(raw: object) -> str | None:
    if not isinstance(raw, str):
        return None
    stripped = raw.strip()
    return stripped or None


@dataclass(frozen=True)
class RuntimeSttConfig:
    provider: SttProviderName | None = "groq"
    model: str = DEFAULT_STT_MODEL
    base_url: str | None = None
    api_key: str | None = None

    def __repr__(self) -> str:
        redacted = "[REDACTED]" if self.api_key else None
        return (
            f"RuntimeSttConfig(provider={self.provider!r}, model={self.model!r}, "
            f"base_url={self.base_url!r}, api_key={redacted!r})"
        )

    @classmethod
    def from_payload(cls, raw: object) -> "RuntimeSttConfig":
        if not isinstance(raw, dict):
            return cls()
        raw_provider = str(raw.get("provider", "groq") or "groq").strip().lower()
        provider: SttProviderName | None = (
            cast(SttProviderName, raw_provider)
            if raw_provider in SUPPORTED_STT_PROVIDERS
            else None
        )
        model = str(raw.get("model", DEFAULT_STT_MODEL) or DEFAULT_STT_MODEL).strip()
        return cls(
            provider=provider,
            model=model or DEFAULT_STT_MODEL,
            base_url=_clean_optional_str(raw.get("base_url")),
            api_key=_clean_optional_str(raw.get("api_key")),
        )


@dataclass(frozen=True)
class RuntimeTtsConfig:
    provider: TtsProviderName | None = "piper"
    voice: str = "auto"
    model: str | None = None
    base_url: str | None = None
    api_key: str | None = None

    def __repr__(self) -> str:
        redacted = "[REDACTED]" if self.api_key else None
        return (
            f"RuntimeTtsConfig(provider={self.provider!r}, voice={self.voice!r}, "
            f"model={self.model!r}, base_url={self.base_url!r}, api_key={redacted!r})"
        )

    @classmethod
    def from_payload(cls, raw: object) -> "RuntimeTtsConfig":
        if not isinstance(raw, dict):
            return cls()
        raw_provider = str(raw.get("provider", "piper") or "piper").strip().lower()
        provider: TtsProviderName | None = (
            cast(TtsProviderName, raw_provider)
            if raw_provider in SUPPORTED_TTS_PROVIDERS
            else None
        )
        voice = str(raw.get("voice", "auto") or "auto").strip()
        return cls(
            provider=provider,
            voice=voice or "auto",
            model=_clean_optional_str(raw.get("model")),
            base_url=_clean_optional_str(raw.get("base_url")),
            api_key=_clean_optional_str(raw.get("api_key")),
        )


@dataclass(frozen=True)
class RuntimeSpeechConfig:
    stt: RuntimeSttConfig = field(default_factory=RuntimeSttConfig)
    tts: RuntimeTtsConfig = field(default_factory=RuntimeTtsConfig)

    @classmethod
    def from_ipc_payload(cls, payload: dict[str, object]) -> "RuntimeSpeechConfig":
        return cls(
            stt=RuntimeSttConfig.from_payload(payload.get("stt")),
            tts=RuntimeTtsConfig.from_payload(payload.get("tts")),
        )


@dataclass(frozen=True)
class SynthesizedAudio:
    wav_bytes: bytes
    sample_rate: int
    channels: int
    language: str
    engine: TtsProviderName
    voice_id: str
    fallback_used: bool = False

    def to_ipc_payload(self, cmd_id: str, text: str) -> dict[str, object]:
        return {
            "type": "audio.reply",
            "id": cmd_id,
            "audio_base64": base64.b64encode(self.wav_bytes).decode("ascii"),
            "mime_type": "audio/wav",
            "sample_rate": self.sample_rate,
            "channels": self.channels,
            "language": self.language,
            "engine": self.engine,
            "fallback_used": self.fallback_used,
            "voice_id": self.voice_id,
            "text": text,
        }


class SpeechError(Exception):
    def __init__(self, code: SpeechErrorCode, detail: str) -> None:
        super().__init__(detail)
        self.code: SpeechErrorCode = code
        self.detail = detail

    def owner_message(self, language: str = "en") -> str:
        if language == "ar":
            messages: dict[SpeechErrorCode, str] = {
                "stt_not_configured": "لم يتم تهيئة مفتاح خدمة تحويل الصوت إلى نص في الإعدادات. يرجى ضبط المفتاح وإعادة المحاولة.",
                "stt_auth_failed": "رفض مزود تحويل الصوت إلى نص مفتاح API. يرجى التحقق من المفتاح في الإعدادات ثم إعادة المحاولة.",
                "stt_rate_limited": "تم تجاوز حد الطلبات لدى مزود تحويل الصوت إلى نص. يرجى الانتظار قليلًا وإعادة المحاولة.",
                "stt_network_error": "تعذر الاتصال بخدمة تحويل الصوت إلى نص. يرجى التحقق من الشبكة وإعادة المحاولة.",
                "stt_provider_error": "حدث خطأ غير متوقع من خدمة تحويل الصوت إلى نص. يرجى إعادة المحاولة.",
                "stt_empty_audio": "لم يتم التقاط كلام واضح في الأمر الصوتي. يرجى المحاولة مرة أخرى.",
                "tts_error": "تعذر توليد الرد الصوتي.",
            }
            return messages[self.code]

        messages = {
            "stt_not_configured": "No Cloud STT API key is configured in Settings. Please configure Groq or OpenAI and issue the command again.",
            "stt_auth_failed": "The Cloud STT provider rejected your API key. Check your key in Settings and issue the command again.",
            "stt_rate_limited": "The Cloud STT provider rate-limited this request. Wait a moment and issue the command again.",
            "stt_network_error": "Could not reach the Cloud STT provider. Check your network connection and issue the command again.",
            "stt_provider_error": "The Cloud STT provider returned an unexpected error. Please issue the command again.",
            "stt_empty_audio": "No clear speech was recognized in that command. Please try again.",
            "tts_error": "Speech synthesis failed.",
        }
        return messages[self.code]
