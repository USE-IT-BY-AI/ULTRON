import argparse
import hmac
import json
import os
import socket
import sys

from fastapi import FastAPI, WebSocket, WebSocketDisconnect, status
import uvicorn

from app.router.hybrid_router import ABORT_REPLY_EN, HybridRouter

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


async def _send_state(
    websocket: WebSocket,
    state: str,
    *,
    transcript: str = "",
    detail: str = "",
) -> None:
    await websocket.send_json(
        {
            "type": "ui.state_update",
            "state": state,
            "transcript": transcript,
            "detail": detail,
        }
    )


@app.get("/health")
async def health() -> dict[str, str]:
    return {"status": "ok"}


@app.websocket("/ws")
async def websocket_endpoint(websocket: WebSocket) -> None:
    if not _is_authorized(websocket):
        await websocket.close(code=status.WS_1008_POLICY_VIOLATION)
        return

    await websocket.accept()
    try:
        while True:
            payload = await websocket.receive_json()
            msg_type = payload.get("type")

            if msg_type == "ping":
                await websocket.send_json({"type": "pong"})
                continue

            if msg_type in ("command.execute", "audio.command_stream"):
                cmd_id = str(payload.get("id", ""))
                text = str(payload.get("text") or payload.get("transcript") or "")

                await _send_state(websocket, "listening", transcript=text)
                await _send_state(websocket, "thinking", transcript=text)
                result = _router.handle_command(text)
                await _send_state(
                    websocket,
                    "acting",
                    transcript=text,
                    detail=str(result["reply"]),
                )
                await websocket.send_json(
                    {
                        "type": "command.result",
                        "id": cmd_id,
                        **result,
                    }
                )
                await _send_state(websocket, "standby")
                continue

            if msg_type == "security.abort":
                cmd_id = str(payload.get("id", ""))
                await _send_state(websocket, "standby", detail="Aborted")
                await websocket.send_json(
                    {
                        "type": "command.result",
                        "id": cmd_id,
                        "handled_by": "fast_path",
                        "action": "abort",
                        "language": "en",
                        "reply": ABORT_REPLY_EN,
                        "aborted": True,
                    }
                )
    except WebSocketDisconnect:
        return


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
    parser.add_argument("--port", type=int, default=int(os.environ.get("ULTRON_IPC_PORT", "0")))
    args = parser.parse_args(sys.argv[1:])
    run_server(host=args.host, port=args.port)

