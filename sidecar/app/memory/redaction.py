from __future__ import annotations

from datetime import datetime, timezone
import re

_MIN_BASE64_BLOB_CHARS = 32
_AR_DIACRITICS_CLASS = r"[\u064B-\u065F\u0670\u0640]*"


def _ar_phrase(phrase: str) -> str:
    parts: list[str] = []
    for ch in phrase:
        if ch == " ":
            parts.append(r"\s+")
        elif "\u0621" <= ch <= "\u064A":
            parts.append(re.escape(ch) + _AR_DIACRITICS_CLASS)
        else:
            parts.append(re.escape(ch))
    return "".join(parts)

_SENSITIVE_KEY_NAMES = frozenset(
    {
        "api_key",
        "apikey",
        "api-key",
        "x-api-key",
        "x_api_key",
        "xi-api-key",
        "xi_api_key",
        "x-goog-api-key",
        "openai_api_key",
        "anthropic_api_key",
        "groq_api_key",
        "access_token",
        "refresh_token",
        "auth_token",
        "id_token",
        "client_secret",
        "private_key",
        "cookie",
        "set-cookie",
        "password",
        "wifi_password",
        "network_password",
        "passwd",
        "passcode",
        "secret",
        "token",
        "authorization",
        "audio_base64",
        "screenshot_base64",
        "png_base64",
        "image_base64",
        "image",
        "screenshot",
        "raw_audio",
    }
)

_SENSITIVE_FIELD_RE = re.compile(
    r"(?i)(?:[\"']?(?:[a-z0-9_-]*(?:x[_-]?api[_-]?key|xi[_-]?api[_-]?key|x[_-]?goog[_-]?api[_-]?key|"
    r"api[_-]?key|password|passwd|passcode|client[_-]?secret|private[_-]?key|secret|"
    r"access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|token)|"
    r"authorization|set-cookie|cookie|audio_base64|screenshot_base64|png_base64|image_base64|screenshot|raw_audio)[\"']?"
    r"\s*[:=]\s*)"
    r"(?:\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\])*'|[^\s,;}\]]+)"
)
_URL_QUERY_SECRET_RE = re.compile(
    r"(?i)([?&](?:key|api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|token|secret)=)([^&#\s]+)"
)
_SPOKEN_SECRET_EN_RE = re.compile(
    r"(?i)\b((?:my\s+)?(?:wi-?fi\s+password|password|passcode|pin|api\s+key|secret\s+key)\s+is)\s+([^,;.!?\r\n]+)"
)
_AR_SECRET_LABELS = "|".join(
    _ar_phrase(p)
    for p in (
        "كلمة السر",
        "كلمة المرور",
        "كلمة سر الواي فاي",
        "كلمه السر",
        "كلمه المرور",
        "الرقم السري",
        "الباسوورد",
        "باسوورد",
        "الباسورد",
        "باسورد",
        "مفتاح api",
    )
)
_SPOKEN_SECRET_AR_RE = re.compile(
    rf"((?:{_AR_SECRET_LABELS})(?:\s+(?:{_ar_phrase('هي')}|{_ar_phrase('هو')}))?)\s+([^,،;.!؟\r\n]+)",
    re.IGNORECASE,
)
_BEARER_RE = re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._\-+/=]{8,}")
_KNOWN_KEY_PREFIX_RE = re.compile(
    r"\b(?:sk-(?:ant-|or-v1-|proj-)?[A-Za-z0-9_\-]{8,}|gsk_[A-Za-z0-9_\-]{8,}|"
    r"AIza[A-Za-z0-9_\-]{12,}|hf_[A-Za-z0-9]{10,}|ghp_[A-Za-z0-9]{10,}|"
    r"github_pat_[A-Za-z0-9_]{12,}|AKIA[0-9A-Z]{16}|xi[-_][A-Za-z0-9_\-]{8,}|"
    r"eyJ[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+)\b"
)
_DATA_URI_BINARY_RE = re.compile(
    r"(?i)data:(?:audio|image|video|application/octet-stream)/[^;\s]+;base64,[A-Za-z0-9+/_=\-\s]{16,}"
)
_WRAPPED_BASE64_RE = re.compile(
    r"(?<![A-Za-z0-9_\-])(?:[A-Za-z0-9+/_-]{20,}[\r\n]+)+[A-Za-z0-9+/_-]{16,}={0,2}(?![A-Za-z0-9_\-])"
)
_LONG_BASE64_RE = re.compile(
    rf"(?<![A-Za-z0-9_\-])[A-Za-z0-9+/_-]{{{_MIN_BASE64_BLOB_CHARS},}}={{0,2}}(?![A-Za-z0-9_\-])"
)


def format_iso_utc(epoch_ms: int) -> str:
    dt = datetime.fromtimestamp(epoch_ms / 1000.0, tz=timezone.utc)
    return dt.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def parse_iso_timestamp_ms(raw: str, *, end_of_day_if_date: bool = False) -> int:
    clean = raw.strip()
    if not clean:
        raise ValueError("Timestamp cannot be empty.")
    if len(clean) == 10 and clean[4] == "-" and clean[7] == "-":
        suffix = (
            "T23:59:59.999+00:00" if end_of_day_if_date else "T00:00:00.000+00:00"
        )
        clean = f"{clean}{suffix}"
    elif clean.endswith("Z"):
        clean = f"{clean[:-1]}+00:00"
    dt = datetime.fromisoformat(clean)
    if dt.tzinfo is None:
        dt = dt.replace(tzinfo=timezone.utc)
    return int(dt.timestamp() * 1000)


def sanitize_audit_text(value: object) -> str:
    """Convert to clean UTF-8 text and strip secrets, passwords, keys, audio, or images."""
    if value is None:
        return ""
    if isinstance(value, (bytes, bytearray, memoryview)):
        return "[BINARY_OMITTED]"
    text = str(value)
    if not text:
        return ""
    text = _DATA_URI_BINARY_RE.sub("[BINARY_OMITTED]", text)
    text = _URL_QUERY_SECRET_RE.sub(r"\1[REDACTED]", text)
    text = _SENSITIVE_FIELD_RE.sub(
        lambda m: f"{m.group(0).split(':', 1)[0].split('=', 1)[0]}=[REDACTED]",
        text,
    )
    text = _SPOKEN_SECRET_EN_RE.sub(r"\1 [REDACTED]", text)
    text = _SPOKEN_SECRET_AR_RE.sub(r"\1 [REDACTED]", text)
    text = _BEARER_RE.sub("Bearer [REDACTED]", text)
    text = _KNOWN_KEY_PREFIX_RE.sub("[REDACTED_KEY]", text)
    text = _WRAPPED_BASE64_RE.sub("[BINARY_OMITTED]", text)
    text = _LONG_BASE64_RE.sub(
        lambda m: "[BINARY_OMITTED]"
        if len(m.group(0)) >= 64
        or any(c in m.group(0) for c in "+/-_=")
        or any(c.isdigit() for c in m.group(0))
        else m.group(0),
        text,
    )
    return text.strip()


def sanitize_audit_value(value: object) -> object:
    """Recursively sanitize nested JSON-compatible values before SQLite storage."""
    if value is None or isinstance(value, (bool, int, float)):
        return value
    if isinstance(value, (bytes, bytearray, memoryview)):
        return "[BINARY_OMITTED]"
    if isinstance(value, str):
        return sanitize_audit_text(value)
    if isinstance(value, dict):
        return sanitize_audit_mapping(value)
    if isinstance(value, (list, tuple)):
        return [sanitize_audit_value(item) for item in value]
    return sanitize_audit_text(value)


def sanitize_audit_mapping(
    mapping: dict[str, object] | None,
) -> dict[str, object] | None:
    if mapping is None:
        return None
    cleaned: dict[str, object] = {}
    for raw_key, raw_val in mapping.items():
        key = str(raw_key)
        normalized_key = key.strip().lower()
        if normalized_key in _SENSITIVE_KEY_NAMES:
            cleaned[key] = "[REDACTED]"
        else:
            cleaned[key] = sanitize_audit_value(raw_val)
    return cleaned
