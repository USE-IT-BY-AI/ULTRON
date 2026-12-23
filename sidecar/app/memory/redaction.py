from __future__ import annotations

from datetime import datetime, timezone
import re

_MIN_BASE64_BLOB_CHARS = 64

_SENSITIVE_KEY_NAMES = frozenset(
    {
        "api_key",
        "apikey",
        "api-key",
        "x-api-key",
        "x_api_key",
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
    r"(?i)(?:[\"']?(?:x[_-]?api[_-]?key|api[_-]?key|wifi_password|network_password|password|passwd|passcode|secret|token|authorization|"
    r"audio_base64|screenshot_base64|png_base64|image_base64|screenshot|raw_audio)[\"']?"
    r"\s*[:=]\s*)"
    r"(?:\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\])*'|[^\s,;}\]]+)"
)
_SPOKEN_SECRET_EN_RE = re.compile(
    r"(?i)\b((?:my\s+)?(?:password|passcode|api\s+key|secret\s+key)\s+is)\s+([^\s,;.!?]+)"
)
_SPOKEN_SECRET_AR_RE = re.compile(
    r"((?:كلمة\s+السر|كلمة\s+المرور|الباسورد|مفتاح\s+api)(?:\s+(?:هي|هو))?)\s+([^\s,،;.!؟]+)",
    re.IGNORECASE,
)
_BEARER_RE = re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._\-+/=]{8,}")
_KNOWN_KEY_PREFIX_RE = re.compile(
    r"\b(?:sk-(?:ant-|or-v1-|proj-)?[A-Za-z0-9_\-]{8,}|gsk_[A-Za-z0-9_\-]{8,}|"
    r"AIza[A-Za-z0-9_\-]{12,})\b"
)
_DATA_URI_BINARY_RE = re.compile(
    r"(?i)data:(?:audio|image|video|application/octet-stream)/[^;\s]+;base64,[A-Za-z0-9+/=]{16,}"
)
_LONG_BASE64_RE = re.compile(
    rf"(?<![A-Za-z0-9_\-])[A-Za-z0-9+/]{{{_MIN_BASE64_BLOB_CHARS},}}={{0,2}}(?![A-Za-z0-9_\-])"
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
    text = _SENSITIVE_FIELD_RE.sub(
        lambda m: f"{m.group(0).split(':', 1)[0].split('=', 1)[0]}=[REDACTED]",
        text,
    )
    text = _SPOKEN_SECRET_EN_RE.sub(r"\1 [REDACTED]", text)
    text = _SPOKEN_SECRET_AR_RE.sub(r"\1 [REDACTED]", text)
    text = _BEARER_RE.sub("Bearer [REDACTED]", text)
    text = _KNOWN_KEY_PREFIX_RE.sub("[REDACTED_KEY]", text)
    text = _LONG_BASE64_RE.sub("[BINARY_OMITTED]", text)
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
