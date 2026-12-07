import re

_ARABIC_WORD_RE = re.compile(r"[\u0600-\u06FF]+")
_LATIN_WORD_RE = re.compile(r"[A-Za-z]+")

_LANGUAGE_ALIASES: dict[str, str] = {
    "ar": "ar",
    "ara": "ar",
    "arabic": "ar",
    "en": "en",
    "eng": "en",
    "english": "en",
    "fr": "fr",
    "fra": "fr",
    "french": "fr",
    "de": "de",
    "deu": "de",
    "german": "de",
    "es": "es",
    "spa": "es",
    "spanish": "es",
}


def normalize_language_code(raw: str | None) -> str | None:
    if not raw:
        return None
    cleaned = raw.strip().lower().replace("_", "-")
    if not cleaned:
        return None
    if cleaned in _LANGUAGE_ALIASES:
        return _LANGUAGE_ALIASES[cleaned]
    primary = cleaned.split("-", 1)[0]
    return _LANGUAGE_ALIASES.get(primary, primary)


def detect_dominant_language(text: str, stt_language: str | None = None) -> str:
    arabic_words = len(_ARABIC_WORD_RE.findall(text))
    latin_words = len(_LATIN_WORD_RE.findall(text))
    hinted = normalize_language_code(stt_language)

    if arabic_words > 0 and latin_words > 0:
        # When counts tie (e.g., "افتح Safari"), prefer Arabic since English app/tool nouns
        # commonly appear inside Arabic Commands even if STT hints "english".
        return "ar" if arabic_words >= latin_words else "en"

    if arabic_words > 0:
        return "ar"

    return hinted or "en"
