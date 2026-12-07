import re

_ARABIC_WORD_RE = re.compile(r"[\u0600-\u06FF]+")
_LATIN_WORD_RE = re.compile(r"[A-Za-z]+")
_LEADING_TOKEN_RE = re.compile(r"[\u0600-\u06FFA-Za-z]+")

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
    latin_tokens = _LATIN_WORD_RE.findall(text)
    latin_words = len(latin_tokens)
    hinted = normalize_language_code(stt_language)

    if arabic_words > 0 and latin_words > 0:
        if arabic_words >= latin_words:
            return "ar"
        first_match = _LEADING_TOKEN_RE.search(text)
        first_is_arabic = bool(
            first_match and _ARABIC_WORD_RE.fullmatch(first_match.group(0))
        )
        lowercase_latin = sum(1 for tok in latin_tokens if tok.islower())
        # Arabic Commands containing multi-word English app/proper nouns
        # (e.g., "افتح Visual Studio Code") stay Arabic when they open in Arabic
        # without an English lowercase clause dominating the sentence.
        if first_is_arabic and lowercase_latin <= arabic_words:
            return "ar"
        return "en"

    if arabic_words > 0:
        return "ar"

    return hinted or "en"
