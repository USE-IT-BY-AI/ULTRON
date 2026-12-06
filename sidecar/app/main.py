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

from app.router.hybrid_router import HybridRouter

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


async def _send_json_locked(
    websocket: WebSocket, send_lock: asyncio.Lock, payload: dict[str, object]
) -> None:
    async with send_lock:
        await websocket.send_json(payload)


async def _send_state(
    websocket: WebSocket,
    send_lock: asyncio.Lock,
    state: str,
    *,
    transcript: str = "",
    detail: str = "",
) -> None:
    await _send_json_locked(
        websocket,
        send_lock,
        {
            "type": "ui.state_update",
            "state": state,
            "transcript": transcript,
            "detail": detail,
        },
    )


async def _execute_command(
    websocket: WebSocket,
    send_lock: asyncio.Lock,
    cmd_id: str,
    text: str,
) -> None:
    await _send_state(websocket, send_lock, "listening", transcript=text)
    await _send_state(websocket, send_lock, "thinking", transcript=text)
    outcome = _router.handle_command(text)
    await _send_state(
        websocket,
        send_lock,
        "acting",
        transcript=text,
        detail=outcome.reply,
    )
    await _send_json_locked(websocket, send_lock, outcome.to_ipc_payload(cmd_id))
    await _send_state(websocket, send_lock, "standby")


@app.get("/health")
async def health() -> dict[str, str]:
    return {"status": "ok"}


@app.websocket("/ws")
async def websocket_endpoint(websocket: WebSocket) -> None:
    if not _is_authorized(websocket):
        await websocket.close(code=status.WS_1008_POLICY_VIOLATION)
        return

    await websocket.accept()
    send_lock = asyncio.Lock()
    active_task: asyncio.Task[None] | None = None

    try:
        while True:
            payload = await websocket.receive_json()
            msg_type = payload.get("type")

            if msg_type == "ping":
                await _send_json_locked(websocket, send_lock, {"type": "pong"})
                continue

            if msg_type == "command.execute":
                if active_task is not None and not active_task.done():
                    active_task.cancel()
                    with suppress(asyncio.CancelledError):
                        await active_task

                cmd_id = str(payload.get("id", ""))
                text = str(payload.get("text") or "")
                active_task = asyncio.create_task(
                    _execute_command(websocket, send_lock, cmd_id, text)
                )
                # Yield so immediate sequential fast-path execution finishes in order,
                # while remaining interruptible if a concurrent security.abort arrives.
                await asyncio.sleep(0)
                continue

            if msg_type == "security.abort":
                if active_task is not None and not active_task.done():
                    active_task.cancel()
                    with suppress(asyncio.CancelledError):
                        await active_task
                active_task = None

                cmd_id = str(payload.get("id", ""))
                await _send_state(websocket, send_lock, "standby", detail="Aborted")
                await _send_json_locked(
                    websocket,
                    send_lock,
                    _router.abort_outcome().to_ipc_payload(cmd_id),
                )
    except WebSocketDisconnect:
        return
    finally:
        if active_task is not None and not active_task.done():
            active_task.cancel()
            with suppress(asyncio.CancelledError):
                await active_task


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
