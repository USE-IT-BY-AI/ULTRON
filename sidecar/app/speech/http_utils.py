import ipaddress
import re
from urllib.parse import urlparse

import httpx

from app.speech.config import SpeechError, SpeechErrorCode

MAX_HTTP_RESPONSE_BYTES = 8 * 1024 * 1024
_BLOCKED_METADATA_IPV6 = ipaddress.IPv6Address("fd00:ec2::254")
_BLOCKED_METADATA_HOSTS = frozenset(
    {
        "169.254.169.254",
        "metadata.google.internal",
        "metadata.goog",
    }
)
_CTRL_OR_WS_RE = re.compile(r"[\s\x00-\x1f\x7f]")
_NUMERIC_IPV4_LABEL_RE = re.compile(r"^(?:0[xX][0-9a-fA-F]+|[0-9]+)$")


def _is_disallowed_ip(ip: ipaddress.IPv4Address | ipaddress.IPv6Address) -> bool:
    if isinstance(ip, ipaddress.IPv6Address):
        if ip == _BLOCKED_METADATA_IPV6 or ip.is_link_local or ip.is_unspecified:
            return True
        if ip.ipv4_mapped is not None:
            return ip.ipv4_mapped.is_link_local or ip.ipv4_mapped.is_unspecified
        return False
    return ip.is_link_local or ip.is_unspecified


def is_valid_http_url(url: str | None) -> bool:
    if not url or not isinstance(url, str):
        return False
    stripped = url.strip()
    if not stripped or _CTRL_OR_WS_RE.search(stripped):
        return False
    try:
        parsed = urlparse(stripped)
        _ = parsed.port
    except ValueError:
        return False
    if parsed.scheme.lower() not in {"http", "https"} or not parsed.netloc:
        return False
    if parsed.username is not None or parsed.password is not None:
        return False
    hostname = (parsed.hostname or "").strip().lower().rstrip(".")
    if not hostname or hostname in _BLOCKED_METADATA_HOSTS:
        return False
    try:
        ip = ipaddress.ip_address(hostname)
    except ValueError:
        # Reject alternate numeric/hex/octal IPv4 encodings (e.g. 2852039166, 0xa9fea9fe, 0251.0376.0251.0376).
        labels = hostname.split(".")
        if labels and all(_NUMERIC_IPV4_LABEL_RE.match(lbl) for lbl in labels):
            return False
        return True
    return not _is_disallowed_ip(ip)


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
    max_response_bytes: int = MAX_HTTP_RESPONSE_BYTES,
) -> httpx.Response:
    if not is_valid_http_url(url):
        raise SpeechError(network_error_code, "Refused disallowed endpoint URL.")
    try:
        async with httpx.AsyncClient(
            timeout=timeout_seconds,
            transport=httpx.AsyncHTTPTransport(retries=0),
        ) as client:
            async with client.stream(
                "POST",
                url,
                headers=headers,
                json=json_body,
                data=data,
                files=files,
            ) as response:
                chunks: list[bytes] = []
                total = 0
                async for chunk in response.aiter_bytes():
                    total += len(chunk)
                    if total > max_response_bytes:
                        raise SpeechError(
                            network_error_code,
                            f"Response exceeded safe size limit ({max_response_bytes} bytes).",
                        )
                    chunks.append(chunk)
                # aiter_bytes() yields already-decompressed payload bytes; strip encoding/length
                # so httpx.Response does not attempt a second decompression pass.
                clean_headers = httpx.Headers(
                    [
                        (k, v)
                        for k, v in response.headers.multi_items()
                        if k.lower() not in {"content-encoding", "content-length"}
                    ]
                )
                return httpx.Response(
                    status_code=response.status_code,
                    headers=clean_headers,
                    content=b"".join(chunks),
                    request=response.request,
                )
    except SpeechError:
        raise
    except (httpx.HTTPError, OSError, TimeoutError) as exc:
        raise SpeechError(network_error_code, sanitize_secret(str(exc), api_key)) from exc
