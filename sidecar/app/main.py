import argparse
import asyncio
from contextlib import suppress
import hmac
import json
import os
import socket
import sys

from fastapi import FastAPI, WebSocket, WebSocketDisconnect, status
import uvicorn

from app.brain.llm_client import BrainError, RuntimeLlmConfig
from app.router.hybrid_router import CommandOutcome, HybridRouter, detect_language

app = FastAPI(title="ULTRON Sidecar", version="0.1.0")
_router = HybridRouter()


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


class _WsSession:
    def __init__(self, websocket: WebSocket) -> None:
        self._websocket = websocket
        self._send_lock = asyncio.Lock()
        self._active_task: asyncio.Task[None] | None = None
        self._runtime_config = RuntimeLlmConfig()

    def update_runtime_config(self, payload: dict[str, object]) -> None:
        self._runtime_config = RuntimeLlmConfig.from_ipc_payload(payload)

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

    async def start_command(self, cmd_id: str, text: str) -> None:
        await self.cancel_active_task()
        self._active_task = asyncio.create_task(self._execute_command(cmd_id, text))
        # Yield so immediate sequential fast-path execution finishes in order,
        # while remaining interruptible if a concurrent security.abort arrives.
        await asyncio.sleep(0)

    async def _execute_command(self, cmd_id: str, text: str) -> None:
        await self.send_state("listening", transcript=text)
        await self.send_state("thinking", transcript=text)
        try:
            outcome = await _router.handle_command(text, self._runtime_config)
        except asyncio.CancelledError:
            raise
        except Exception:
            lang = detect_language(text)
            outcome = CommandOutcome(
                handled_by="error",
                action="error",
                language=lang,
                reply=BrainError("provider_error", "unexpected runtime failure").user_message(lang),
                aborted=False,
                error_code="provider_error",
            )
        await self.send_state("acting", transcript=text, detail=outcome.reply)
        await self.send_json(outcome.to_ipc_payload(cmd_id))
        await self.send_state("standby")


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
