from urllib.parse import urlparse

import httpx

from app.speech.config import SpeechError, SpeechErrorCode


def is_valid_http_url(url: str | None) -> bool:
    if not url:
        return False
    parsed = urlparse(url)
    return parsed.scheme.lower() in {"http", "https"} and bool(parsed.netloc)


def sanitize_secret(text: str, *secrets: str | None) -> str:
    cleaned = text
    for secret in secrets:
        if secret and secret in cleaned:
            cleaned = cleaned.replace(secret, "[REDACTED]")
    return cleaned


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
