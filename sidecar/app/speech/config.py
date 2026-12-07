from dataclasses import dataclass, field
import io
from typing import Literal
from urllib.parse import urlparse
import wave

import httpx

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


def is_valid_http_url(url: str | None) -> bool:
    if not url:
        return False
    parsed = urlparse(url)
    return parsed.scheme.lower() in {"http", "https"} and bool(parsed.netloc)


def resolve_endpoint_url(
    base_url: str | None,
    default_url: str,
    *,
    suffix: str = "",
    error_code: SpeechErrorCode,
    label: str,
) -> str:
    if not base_url:
        return default_url
    if not is_valid_http_url(base_url):
        raise SpeechError(error_code, f"Invalid base URL for {label}.")
    trimmed = base_url.rstrip("/")
    if suffix and not trimmed.endswith(suffix):
        return f"{trimmed}{suffix}"
    return trimmed


def has_wav_header(data: bytes) -> bool:
    return data.startswith(b"RIFF") and b"WAVE" in data[:16]


def read_wav_metadata(wav_bytes: bytes) -> tuple[int, int]:
    if not has_wav_header(wav_bytes):
        raise SpeechError("tts_error", "Cloud TTS did not return a valid RIFF WAV payload.")
    try:
        with wave.open(io.BytesIO(wav_bytes), "rb") as wav:
            return wav.getframerate(), wav.getnchannels()
    except wave.Error as exc:
        raise SpeechError("tts_error", f"Malformed WAV from Cloud TTS: {exc}") from exc


async def post_no_retry(
    url: str,
    *,
    headers: dict[str, str],
    timeout_seconds: float,
    api_key: str,
    network_error_code: SpeechErrorCode,
    json_body: dict[str, object] | None = None,
    data: dict[str, str] | None = None,
    files: dict[str, tuple[str, bytes, str]] | None = None,
) -> httpx.Response:
    try:
        async with httpx.AsyncClient(
            timeout=timeout_seconds,
            transport=httpx.AsyncHTTPTransport(retries=0),
        ) as client:
            return await client.post(
                url,
                headers=headers,
                json=json_body,
                data=data,
                files=files,
            )
    except (httpx.HTTPError, OSError, TimeoutError) as exc:
        raise SpeechError(network_error_code, sanitize_secret(str(exc), api_key)) from exc


def sanitize_secret(text: str, *secrets: str | None) -> str:
    cleaned = text
    for secret in secrets:
        if secret and secret in cleaned:
            cleaned = cleaned.replace(secret, "[REDACTED]")
    return cleaned


def _clean_optional_str(raw: object) -> str | None:
    if not isinstance(raw, str):
        return None
    stripped = raw.strip()
    return stripped or None


@dataclass(frozen=True)
class RuntimeSttConfig:
    provider: str = "groq"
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
        provider = str(raw.get("provider", "groq") or "groq").strip().lower()
        model = str(raw.get("model", DEFAULT_STT_MODEL) or DEFAULT_STT_MODEL).strip()
        return cls(
            provider=provider,
            model=model or DEFAULT_STT_MODEL,
            base_url=_clean_optional_str(raw.get("base_url")),
            api_key=_clean_optional_str(raw.get("api_key")),
        )


@dataclass(frozen=True)
class RuntimeTtsConfig:
    provider: str = "piper"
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
        provider = str(raw.get("provider", "piper") or "piper").strip().lower()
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
