import argparse
import asyncio
import base64
import binascii
from contextlib import suppress
from dataclasses import dataclass, replace
import hmac
import json
import os
import socket
import sys

from fastapi import FastAPI, WebSocket, WebSocketDisconnect, status
import uvicorn

from app.brain.llm_client import BrainError, RuntimeLlmConfig
from app.router.hybrid_router import CommandOutcome, HybridRouter
from app.speech.config import RuntimeSpeechConfig, SpeechError, SynthesizedAudio
from app.speech.language import detect_dominant_language
from app.speech.pipeline import SpeechPipeline

app = FastAPI(title="ULTRON Sidecar", version="0.1.0")
_router = HybridRouter()
_speech = SpeechPipeline()


def _extract_bearer_token(websocket: WebSocket) -> str | None:
    auth_header = websocket.headers.get("authorization")
    if not auth_header:
        return None
    parts = auth_header.split(" ", 1)
    if len(parts) != 2 or parts[0].lower() != "bearer":
        return None
    return parts[1].strip()


def _is_authorized(websocket: WebSocket) -> bool:
    expected = os.environ.get("ULTRON_IPC_TOKEN", "")
    if not expected:
        return False
    provided = _extract_bearer_token(websocket)
    if not provided:
        return False
    return hmac.compare_digest(provided, expected)


def _parse_int(raw: object, default: int) -> int:
    if isinstance(raw, bool):
        return default
    if isinstance(raw, int):
        return raw
    if isinstance(raw, str):
        try:
            return int(raw.strip())
        except ValueError:
            return default
    return default


@dataclass(frozen=True)
class _AudioCommandPayload:
    cmd_id: str
    audio_base64: str
    sample_rate: int
    channels: int
    encoding: str


class _WsSession:
    def __init__(self, websocket: WebSocket) -> None:
        self._websocket = websocket
        self._send_lock = asyncio.Lock()
        self._active_task: asyncio.Task[None] | None = None
        self._runtime_config = RuntimeLlmConfig()
        self._speech_config = RuntimeSpeechConfig()

    def update_runtime_config(self, payload: dict[str, object]) -> None:
        self._runtime_config = RuntimeLlmConfig.from_ipc_payload(payload)
        self._speech_config = RuntimeSpeechConfig.from_ipc_payload(payload)

    async def send_json(self, payload: dict[str, object]) -> None:
        async with self._send_lock:
            await self._websocket.send_json(payload)

    async def send_state(
        self,
        state: str,
        *,
        transcript: str = "",
        detail: str = "",
    ) -> None:
        await self.send_json(
            {
                "type": "ui.state_update",
                "state": state,
                "transcript": transcript,
                "detail": detail,
            }
        )

    async def cancel_active_task(self) -> None:
        if self._active_task is not None and not self._active_task.done():
            self._active_task.cancel()
            with suppress(asyncio.CancelledError):
                await self._active_task
        self._active_task = None

    async def _run_router_safe(
        self, text: str, detected_language: str | None = None
    ) -> CommandOutcome:
        try:
            return await _router.handle_command(
                text,
                self._runtime_config,
                detected_language=detected_language,
            )
        except asyncio.CancelledError:
            raise
        except Exception:
            lang = detect_dominant_language(text, detected_language)
            return CommandOutcome(
                handled_by="error",
                action="error",
                language=lang,
                reply=BrainError("provider_error", "unexpected runtime failure").user_message(lang),
                aborted=False,
                error_code="provider_error",
            )

    async def _try_synthesize_reply(
        self,
        text: str,
        *,
        language: str,
        force_local_piper: bool,
    ) -> SynthesizedAudio | None:
        try:
            return await _speech.synthesize_reply(
                text,
                language=language,
                config=self._speech_config.tts,
                force_local_piper=force_local_piper,
            )
        except asyncio.CancelledError:
            raise
        except Exception:
            return None

    async def start_command(self, cmd_id: str, text: str) -> None:
        await self.cancel_active_task()
        self._active_task = asyncio.create_task(self._execute_command(cmd_id, text))
        # Yield so immediate sequential fast-path execution finishes in order,
        # while remaining interruptible if a concurrent security.abort arrives.
        await asyncio.sleep(0)

    async def start_audio_command(self, request: _AudioCommandPayload) -> None:
        await self.cancel_active_task()
        self._active_task = asyncio.create_task(self._execute_audio_command(request))
        await asyncio.sleep(0)

    async def _execute_command(self, cmd_id: str, text: str) -> None:
        await self.send_state("listening", transcript=text)
        await self.send_state("thinking", transcript=text)
        outcome = await self._run_router_safe(text)
        await self.send_state("acting", transcript=text, detail=outcome.reply)
        await self.send_json(outcome.to_ipc_payload(cmd_id))
        await self.send_state("standby")

    async def _finalize_audio_command(
        self,
        cmd_id: str,
        transcript: str,
        outcome: CommandOutcome,
        *,
        force_local_piper: bool,
    ) -> None:
        await self.send_state("acting", transcript=transcript, detail=outcome.reply)
        audio = await self._try_synthesize_reply(
            outcome.reply,
            language=outcome.language,
            force_local_piper=force_local_piper,
        )
        if audio is not None:
            outcome = replace(
                outcome,
                transcript=transcript,
                tts_engine=audio.engine,
                tts_fallback_used=audio.fallback_used,
            )
            await self.send_json(self._build_audio_reply(cmd_id, outcome.reply, audio))
        else:
            outcome = replace(outcome, transcript=transcript)

        await self.send_json(outcome.to_ipc_payload(cmd_id))
        await self.send_state("standby")

    async def _execute_audio_command(self, request: _AudioCommandPayload) -> None:
        await self.send_state("listening", transcript="", detail="Transcribing...")
        try:
            if request.encoding != "pcm_s16le":
                raise SpeechError(
                    "stt_provider_error",
                    f"Unsupported audio encoding: {request.encoding}",
                )
            try:
                pcm_bytes = base64.b64decode(
                    request.audio_base64.encode("ascii"), validate=True
                )
            except (UnicodeEncodeError, binascii.Error, ValueError) as exc:
                raise SpeechError(
                    "stt_provider_error",
                    f"Invalid base64 audio payload: {exc}",
                ) from exc

            transcript_res = await _speech.transcribe_pcm(
                pcm_bytes,
                self._speech_config.stt,
                sample_rate=request.sample_rate,
                channels=request.channels,
            )
        except asyncio.CancelledError:
            raise
        except SpeechError as err:
            outcome = CommandOutcome(
                handled_by="error",
                action="stt_error",
                language="en",
                reply=err.owner_message("en"),
                aborted=False,
                error_code=err.code,
                transcript="",
            )
            await self._finalize_audio_command(
                request.cmd_id, "", outcome, force_local_piper=True
            )
            return

        await self.send_state(
            "thinking",
            transcript=transcript_res.text,
            detail="Routing command...",
        )
        outcome = await self._run_router_safe(
            transcript_res.text, detected_language=transcript_res.language
        )
        await self._finalize_audio_command(
            request.cmd_id,
            transcript_res.text,
            outcome,
            force_local_piper=(outcome.handled_by == "error"),
        )

    @staticmethod
    def _build_audio_reply(
        cmd_id: str, text: str, audio: SynthesizedAudio
    ) -> dict[str, object]:
        return {
            "type": "audio.reply",
            "id": cmd_id,
            "audio_base64": base64.b64encode(audio.wav_bytes).decode("ascii"),
            "mime_type": "audio/wav",
            "sample_rate": audio.sample_rate,
            "channels": audio.channels,
            "language": audio.language,
            "engine": audio.engine,
            "fallback_used": audio.fallback_used,
            "voice_id": audio.voice_id,
            "text": text,
        }


@app.get("/health")
async def health() -> dict[str, str]:
    return {"status": "ok"}


@app.websocket("/ws")
async def websocket_endpoint(websocket: WebSocket) -> None:
    if not _is_authorized(websocket):
        await websocket.close(code=status.WS_1008_POLICY_VIOLATION)
        return

    await websocket.accept()
    session = _WsSession(websocket)

    try:
        while True:
            payload = await websocket.receive_json()
            msg_type = payload.get("type")

            if msg_type == "ping":
                await session.send_json({"type": "pong"})
                continue

            if msg_type == "config.sync":
                session.update_runtime_config(payload)
                await session.send_json({"type": "config.synced"})
                continue

            if msg_type == "command.execute":
                cmd_id = str(payload.get("id", ""))
                text = str(payload.get("text") or "")
                await session.start_command(cmd_id, text)
                continue

            if msg_type == "audio.command_stream":
                req = _AudioCommandPayload(
                    cmd_id=str(payload.get("id", "")),
                    audio_base64=str(payload.get("audio_base64") or ""),
                    sample_rate=_parse_int(payload.get("sample_rate"), 16_000),
                    channels=_parse_int(payload.get("channels"), 1),
                    encoding=str(payload.get("encoding") or "pcm_s16le").strip().lower(),
                )
                await session.start_audio_command(req)
                continue

            if msg_type == "security.abort":
                await session.cancel_active_task()
                cmd_id = str(payload.get("id", ""))
                await session.send_state("standby", detail="Aborted")
                await session.send_json(_router.abort_outcome().to_ipc_payload(cmd_id))
    except WebSocketDisconnect:
        return
    finally:
        await session.cancel_active_task()


def run_server(host: str = "127.0.0.1", port: int = 0) -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind((host, port))
    sock.listen(128)
    actual_port = sock.getsockname()[1]

    config = uvicorn.Config(app, host=host, port=actual_port, log_level="warning")
    server = uvicorn.Server(config)

    print(json.dumps({"event": "ready", "port": actual_port}), flush=True)
    try:
        server.run(sockets=[sock])
    finally:
        sock.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="ULTRON Python Sidecar")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument(
        "--port", type=int, default=int(os.environ.get("ULTRON_IPC_PORT", "0"))
    )
    args = parser.parse_args(sys.argv[1:])
    run_server(host=args.host, port=args.port)
