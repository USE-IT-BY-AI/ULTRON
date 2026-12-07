from dataclasses import dataclass
import io
import wave

from app.speech.config import SpeechError

EXPECTED_STT_SAMPLE_RATE = 16_000
EXPECTED_STT_CHANNELS = 1


@dataclass(frozen=True)
class WavAudioClip:
    wav_bytes: bytes
    sample_rate: int
    channels: int


def has_wav_header(data: bytes) -> bool:
    return data.startswith(b"RIFF") and b"WAVE" in data[:16]


def read_wav_metadata(
    wav_bytes: bytes, *, error_message: str = "Cloud TTS did not return a valid RIFF WAV payload."
) -> tuple[int, int]:
    if not has_wav_header(wav_bytes):
        raise SpeechError("tts_error", error_message)
    try:
        with wave.open(io.BytesIO(wav_bytes), "rb") as wav:
            return wav.getframerate(), wav.getnchannels()
    except wave.Error as exc:
        raise SpeechError("tts_error", f"Malformed WAV payload: {exc}") from exc


def pcm16_to_wav_bytes(
    pcm_s16le: bytes,
    *,
    sample_rate: int = EXPECTED_STT_SAMPLE_RATE,
    channels: int = EXPECTED_STT_CHANNELS,
) -> bytes:
    if not pcm_s16le:
        raise SpeechError("stt_empty_audio", "Audio command stream is empty.")
    if len(pcm_s16le) % 2 != 0:
        raise SpeechError(
            "stt_provider_error",
            "PCM16 audio buffer length must be a multiple of 2 bytes.",
        )
    if sample_rate <= 0 or channels not in (1, 2):
        raise SpeechError("stt_provider_error", "Invalid WAV parameters.")

    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setnchannels(channels)
        wav.setsampwidth(2)
        wav.setframerate(sample_rate)
        wav.writeframes(pcm_s16le)
    return buf.getvalue()
