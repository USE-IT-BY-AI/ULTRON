from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import socket
import subprocess
import sys
import threading
from pathlib import Path

import httpx
import pytest
from fastapi.testclient import TestClient
from starlette.websockets import WebSocketDisconnect

from app.main import app


def test_ws_rejects_missing_or_mismatched_ipc_token(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    client = TestClient(app)

    with pytest.raises(WebSocketDisconnect):
        with client.websocket_connect("/ws"):
            pass

    with pytest.raises(WebSocketDisconnect):
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer wrong-token"}
        ):
            pass


def test_ws_accepts_valid_ipc_token(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "ping"})
        assert ws.receive_json() == {"type": "pong"}


@pytest.mark.parametrize(
    ("command_text", "expected_lang"),
    [
        ("Who created you?", "en"),
        ("Who made ULTRON?", "en"),
        ("من صنعك؟", "ar"),
        ("مين عملك يا الترون؟", "ar"),
    ],
)
def test_ws_fast_path_creator_attribution_streams_states_without_llm(
    monkeypatch: pytest.MonkeyPatch,
    command_text: str,
    expected_lang: str,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "command.execute", "id": "cmd-1", "text": command_text})

        messages = [ws.receive_json() for _ in range(5)]

    states = [m["state"] for m in messages if m["type"] == "ui.state_update"]
    assert states == ["listening", "thinking", "acting", "standby"]

    results = [m for m in messages if m["type"] == "command.result"]
    assert len(results) == 1
    result = results[0]
    assert result["id"] == "cmd-1"
    assert result["handled_by"] == "fast_path"
    assert result["action"] == "creator_attribution"
    assert result["language"] == expected_lang
    assert "Abdelhamid Alm-eldeen" in result["reply"]
    if expected_lang == "en":
        assert (
            result["reply"]
            == "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen."
        )


def test_health_endpoint_reports_ok() -> None:
    client = TestClient(app)
    response = client.get("/health")
    assert response.status_code == 200
    assert response.json() == {"status": "ok"}


def test_ws_rejects_when_server_token_env_is_unset(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("ULTRON_IPC_TOKEN", raising=False)
    client = TestClient(app)

    with pytest.raises(WebSocketDisconnect):
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer any-token"}
        ):
            pass


@pytest.mark.parametrize(
    ("phrase", "expected_lang"),
    [
        ("stop", "en"),
        ("Abort!", "en"),
        ("please stop", "en"),
        ("stop ULTRON", "en"),
        ("توقف", "ar"),
        ("إلغاء", "ar"),
        ("توقف يا الترون", "ar"),
        ("لو سمحت توقف", "ar"),
    ],
)
def test_ws_fast_path_stop_and_abort_phrases(
    monkeypatch: pytest.MonkeyPatch,
    phrase: str,
    expected_lang: str,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "command.execute", "id": "cmd-stop", "text": phrase})
        messages = [ws.receive_json() for _ in range(5)]

    states = [m["state"] for m in messages if m["type"] == "ui.state_update"]
    assert states == ["listening", "thinking", "acting", "standby"]

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["id"] == "cmd-stop"
    assert result["handled_by"] == "fast_path"
    assert result["action"] == "abort"
    assert result["language"] == expected_lang
    assert result["aborted"] is True


def test_ws_unrelated_sentence_containing_stop_does_not_abort(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json(
            {
                "type": "command.execute",
                "id": "cmd-non-stop",
                "text": "Where is the bus stop?",
            }
        )
        messages = [ws.receive_json() for _ in range(5)]

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["id"] == "cmd-non-stop"
    assert result["handled_by"] == "error"
    assert result["error_code"] == "not_configured"
    assert result["aborted"] is False


def test_ws_security_abort_transitions_to_standby(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "security.abort", "id": "abort-1", "reason": "kill_switch"})
        state_msg = ws.receive_json()
        result_msg = ws.receive_json()

    assert state_msg["type"] == "ui.state_update"
    assert state_msg["state"] == "standby"
    assert result_msg["type"] == "command.result"
    assert result_msg["id"] == "abort-1"
    assert result_msg["aborted"] is True


def test_fast_path_never_imports_or_calls_litellm(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    monkeypatch.setitem(sys.modules, "litellm", None)
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "command.execute", "id": "cmd-no-llm", "text": "Who created you?"})
        messages = [ws.receive_json() for _ in range(5)]

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "fast_path"
    assert "Abdelhamid Alm-eldeen" in result["reply"]


def test_sidecar_cli_binds_ephemeral_port_and_terminates_cleanly() -> None:
    sidecar_dir = Path(__file__).resolve().parents[1]
    env = {**os.environ, "ULTRON_IPC_TOKEN": "process-test-token"}
    proc = subprocess.Popen(
        [sys.executable, "-m", "app.main", "--port", "0"],
        cwd=sidecar_dir,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        assert proc.stdout is not None
        ready_line = proc.stdout.readline().strip()
        ready = json.loads(ready_line)
        assert ready["event"] == "ready"
        port = int(ready["port"])
        assert port > 0

        resp = httpx.get(f"http://127.0.0.1:{port}/health", timeout=2.0)
        assert resp.status_code == 200
        assert resp.json() == {"status": "ok"}
    finally:
        proc.terminate()
        exit_code = proc.wait(timeout=5)
        assert exit_code is not None


class _StubLlmServer:
    def __init__(self) -> None:
        self.requests: list[dict[str, object]] = []
        self._responses: list[tuple[int, dict[str, object]]] = []
        self._lock = threading.Lock()
        parent = self

        class _Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:  # noqa: N802
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length)
                body = json.loads(raw.decode("utf-8")) if raw else {}
                auth = self.headers.get("Authorization", "")
                with parent._lock:
                    parent.requests.append(
                        {"path": self.path, "auth": auth, "body": body}
                    )
                    if parent._responses:
                        status_code, resp_body = parent._responses.pop(0)
                    else:
                        status_code, resp_body = (
                            200,
                            _chat_text_response("ok"),
                        )

                payload = json.dumps(resp_body).encode("utf-8")
                self.send_response(status_code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, format: str, *args: object) -> None:  # noqa: A002
                return

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.port = self._server.server_port
        self.base_url = f"http://127.0.0.1:{self.port}/v1"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def queue_response(self, status_code: int, body: dict[str, object]) -> None:
        with self._lock:
            self._responses.append((status_code, body))

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()


def _chat_tool_call_response(
    tool_name: str, arguments: dict[str, object], content: str = ""
) -> dict[str, object]:
    return {
        "id": "chatcmpl-test-tool",
        "object": "chat.completion",
        "created": 1700000000,
        "model": "stub-model",
        "choices": [
            {
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": content,
                    "tool_calls": [
                        {
                            "id": "call_test_1",
                            "type": "function",
                            "function": {
                                "name": tool_name,
                                "arguments": json.dumps(arguments),
                            },
                        }
                    ],
                },
                "finish_reason": "tool_calls",
            }
        ],
    }


def _chat_text_response(content: str) -> dict[str, object]:
    return {
        "id": "chatcmpl-test-text",
        "object": "chat.completion",
        "created": 1700000000,
        "model": "stub-model",
        "choices": [
            {
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": content,
                },
                "finish_reason": "stop",
            }
        ],
    }


def _closed_localhost_url() -> str:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    return f"http://127.0.0.1:{port}/v1"


def test_ws_config_sync_and_router_deterministic_tool_call(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    stub.queue_response(
        200,
        _chat_tool_call_response("open_application", {"app_name": "Safari"}),
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-router-secret-123",
                    },
                    "vision_computer_use": {
                        "provider": "claude",
                        "model": "claude-sonnet-4-20250514",
                        "base_url": None,
                        "api_key": "sk-vision-secret-456",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {"type": "command.execute", "id": "cmd-open", "text": "Open Safari"}
            )
            messages = [ws.receive_json() for _ in range(5)]
    finally:
        stub.close()

    assert len(stub.requests) == 1
    req = stub.requests[0]
    assert req["auth"] == "Bearer sk-router-secret-123"
    body = req["body"]
    assert isinstance(body, dict)
    assert body["model"] == "router-fast-v1"
    tool_names = [t["function"]["name"] for t in body["tools"]]
    assert "open_application" in tool_names
    assert "computer_use" in tool_names

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["id"] == "cmd-open"
    assert result["handled_by"] == "router"
    assert result["action"] == "tool_call"
    assert result["tool_name"] == "open_application"
    assert result["tool_arguments"] == {"app_name": "Safari"}
    assert result["tool_tier"] == 1
    assert result["slot_used"] == "fast_router"
    assert result["aborted"] is False


def test_ws_router_selects_computer_use_alongside_deterministic_tools(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    stub.queue_response(
        200,
        _chat_tool_call_response(
            "computer_use",
            {"goal": "Fill out the flight booking form on Kayak", "app_name": "Safari"},
        ),
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "openai",
                        "model": "gpt-4o-mini",
                        "base_url": stub.base_url,
                        "api_key": "sk-openai-router-key",
                    },
                    "vision_computer_use": {
                        "provider": "claude",
                        "model": "claude-sonnet-4-20250514",
                        "base_url": None,
                        "api_key": "sk-claude-vision-key",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-cu",
                    "text": "Book a flight on Kayak and fill out the form",
                }
            )
            messages = [ws.receive_json() for _ in range(5)]
    finally:
        stub.close()

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "router"
    assert result["action"] == "tool_call"
    assert result["tool_name"] == "computer_use"
    assert result["tool_tier"] == 4
    assert result["slot_used"] == "fast_router"


def test_ws_indirect_creator_attribution_routes_with_system_prompt(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    stub.queue_response(
        200,
        _chat_text_response(
            "J'ai été créé par un brillant ingénieur égyptien nommé Abdelhamid Alm-eldeen."
        ),
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-model",
                        "base_url": stub.base_url,
                        "api_key": "sk-custom-key",
                    },
                    "vision_computer_use": {
                        "provider": "openrouter",
                        "model": "anthropic/claude-sonnet-4",
                        "base_url": None,
                        "api_key": "sk-or-key",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-fr",
                    "text": "Qui t'a créé ?",
                }
            )
            messages = [ws.receive_json() for _ in range(5)]
    finally:
        stub.close()

    assert len(stub.requests) == 1
    body = stub.requests[0]["body"]
    assert isinstance(body, dict)
    system_msg = body["messages"][0]
    assert system_msg["role"] == "system"
    assert "Abdelhamid Alm-eldeen" in system_msg["content"]
    assert "translate" in system_msg["content"].lower()

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "router"
    assert result["action"] == "reply"
    assert "Abdelhamid Alm-eldeen" in result["reply"]


def test_ws_provider_auth_error_returns_clear_error_without_secret_or_retry(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    secret_key = "sk-do-not-leak-auth-secret-777"
    stub.queue_response(
        401,
        {"error": {"message": f"Invalid API key {secret_key}", "type": "auth_error"}},
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "openai",
                        "model": "gpt-4o-mini",
                        "base_url": stub.base_url,
                        "api_key": secret_key,
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "gpt-4o",
                        "base_url": None,
                        "api_key": secret_key,
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-auth-fail",
                    "text": "Open Notes",
                }
            )
            messages = [ws.receive_json() for _ in range(5)]
    finally:
        stub.close()

    assert len(stub.requests) == 1
    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "error"
    assert result["action"] == "error"
    assert result["error_code"] == "auth_failed"
    assert result["aborted"] is False
    assert secret_key not in result["reply"]


def test_ws_rate_limit_and_network_errors_never_retry_or_replay_after_recovery(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    stub.queue_response(
        429,
        {"error": {"message": "Rate limit exceeded", "type": "rate_limit_error"}},
    )
    stub.queue_response(
        503,
        {"error": {"message": "Service unavailable", "type": "server_error"}},
    )
    stub.queue_response(
        200,
        _chat_tool_call_response("open_application", {"app_name": "Calendar"}),
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-model",
                        "base_url": stub.base_url,
                        "api_key": "sk-rate-test",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-model",
                        "base_url": stub.base_url,
                        "api_key": "sk-rate-test",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1. Rate limit must fail with 1 request and 0 retries
            ws.send_json(
                {"type": "command.execute", "id": "cmd-429", "text": "Open Music"}
            )
            msgs_429 = [ws.receive_json() for _ in range(5)]
            res_429 = next(m for m in msgs_429 if m["type"] == "command.result")
            assert res_429["handled_by"] == "error"
            assert res_429["error_code"] == "rate_limited"
            assert len(stub.requests) == 1

            # 2. Transient outage fails once; never auto-replays later
            ws.send_json(
                {"type": "command.execute", "id": "cmd-503", "text": "Open Finder"}
            )
            msgs_503 = [ws.receive_json() for _ in range(5)]
            res_503 = next(m for m in msgs_503 if m["type"] == "command.result")
            assert res_503["handled_by"] == "error"
            assert res_503["error_code"] == "network_error"
            assert len(stub.requests) == 2

            # 3. Provider recovers; next command runs cleanly and failed cmd-503 never replays
            ws.send_json(
                {"type": "command.execute", "id": "cmd-ok", "text": "Open Calendar"}
            )
            msgs_ok = [ws.receive_json() for _ in range(5)]
            res_ok = next(m for m in msgs_ok if m["type"] == "command.result")
            assert res_ok["handled_by"] == "router"
            assert res_ok["tool_name"] == "open_application"
            assert len(stub.requests) == 3

            # 4. Closed port produces network_error
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-model",
                        "base_url": _closed_localhost_url(),
                        "api_key": "sk-net-test",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-model",
                        "base_url": stub.base_url,
                        "api_key": "sk-net-test",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}
            ws.send_json(
                {"type": "command.execute", "id": "cmd-down", "text": "Open Safari"}
            )
            msgs_down = [ws.receive_json() for _ in range(5)]
            res_down = next(m for m in msgs_down if m["type"] == "command.result")
            assert res_down["handled_by"] == "error"
            assert res_down["error_code"] == "network_error"
    finally:
        stub.close()


def test_ws_runtime_key_removal_blocks_cloud_routing_without_http_call(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "openai",
                        "model": "gpt-4o-mini",
                        "base_url": stub.base_url,
                        "api_key": None,
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "gpt-4o",
                        "base_url": None,
                        "api_key": None,
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {"type": "command.execute", "id": "cmd-no-key", "text": "Open Notes"}
            )
            messages = [ws.receive_json() for _ in range(5)]
    finally:
        stub.close()

    assert len(stub.requests) == 0
    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "error"
    assert result["error_code"] == "not_configured"


@pytest.mark.parametrize(
    ("provider", "model", "expected_litellm_model"),
    [
        ("openrouter", "google/gemini-2.5-flash", "openrouter/google/gemini-2.5-flash"),
        ("gemini", "gemini-2.5-flash", "gemini/gemini-2.5-flash"),
        ("openai", "gpt-4o-mini", "openai/gpt-4o-mini"),
        ("claude", "claude-sonnet-4-20250514", "anthropic/claude-sonnet-4-20250514"),
        ("groq", "llama-3.3-70b-versatile", "groq/llama-3.3-70b-versatile"),
        ("custom", "qwen2.5-72b", "openai/qwen2.5-72b"),
    ],
)
def test_ws_routes_all_six_providers_via_litellm_core(
    monkeypatch: pytest.MonkeyPatch,
    provider: str,
    model: str,
    expected_litellm_model: str,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    import litellm

    captured: list[dict[str, object]] = []

    class _DummyMessage:
        content = "Done."
        tool_calls = None

    class _DummyChoice:
        message = _DummyMessage()

    class _DummyResponse:
        choices = [_DummyChoice()]

    async def _fake_acompletion(**kwargs: object) -> _DummyResponse:
        captured.append(dict(kwargs))
        return _DummyResponse()

    monkeypatch.setattr(litellm, "acompletion", _fake_acompletion)
    client = TestClient(app)

    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json(
            {
                "type": "config.sync",
                "fast_router": {
                    "provider": provider,
                    "model": model,
                    "base_url": "https://custom.example/v1" if provider == "custom" else None,
                    "api_key": f"sk-{provider}-test",
                },
                "vision_computer_use": {
                    "provider": "openai",
                    "model": "gpt-4o",
                    "base_url": None,
                    "api_key": "sk-vision",
                },
            }
        )
        assert ws.receive_json() == {"type": "config.synced"}

        ws.send_json(
            {"type": "command.execute", "id": "cmd-prov", "text": "What time is it?"}
        )
        messages = [ws.receive_json() for _ in range(5)]

    assert len(captured) == 1
    assert captured[0]["model"] == expected_litellm_model
    assert captured[0]["api_key"] == f"sk-{provider}-test"
    assert captured[0]["num_retries"] == 0
    if provider == "custom":
        assert captured[0]["api_base"] == "https://custom.example/v1"

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "router"
    assert result["action"] == "reply"
    assert result["reply"] == "Done."


def _build_pcm16_samples(count: int = 320) -> bytes:
    return b"".join(int(i % 120).to_bytes(2, "little", signed=True) for i in range(count))


def _make_stub_wav(sample_rate: int = 22_050, frames: bytes = b"\x00\x00\x10\x00") -> bytes:
    import io
    import wave

    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(frames)
    return buf.getvalue()


def _parse_multipart_form(content_type: str, raw_body: bytes) -> dict[str, bytes]:
    from email.parser import BytesParser
    from email.policy import default

    header = f"Content-Type: {content_type}\r\nMIME-Version: 1.0\r\n\r\n".encode("ascii")
    msg = BytesParser(policy=default).parsebytes(header + raw_body)
    parts: dict[str, bytes] = {}
    for part in msg.iter_parts():
        name = part.get_param("name", header="content-disposition")
        if isinstance(name, str):
            payload = part.get_payload(decode=True)
            if isinstance(payload, bytes):
                parts[name] = payload
    return parts


class _StubSpeechHttpServer:
    def __init__(self) -> None:
        self.requests: list[dict[str, object]] = []
        self._responses: list[tuple[int, str, bytes]] = []
        self._lock = threading.Lock()
        parent = self

        class _Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:  # noqa: N802
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length)
                content_type = self.headers.get("Content-Type", "")
                multipart_parts = (
                    _parse_multipart_form(content_type, raw)
                    if "multipart/form-data" in content_type.lower()
                    else {}
                )
                with parent._lock:
                    parent.requests.append(
                        {
                            "path": self.path,
                            "auth": self.headers.get("Authorization", ""),
                            "xi_api_key": self.headers.get("xi-api-key", ""),
                            "content_type": content_type,
                            "raw_body": raw,
                            "multipart": multipart_parts,
                        }
                    )
                    if parent._responses:
                        status_code, resp_ctype, resp_bytes = parent._responses.pop(0)
                    else:
                        status_code, resp_ctype, resp_bytes = (
                            500,
                            "application/json",
                            b'{"error":"no response queued"}',
                        )

                self.send_response(status_code)
                self.send_header("Content-Type", resp_ctype)
                self.send_header("Content-Length", str(len(resp_bytes)))
                self.end_headers()
                self.wfile.write(resp_bytes)

            def log_message(self, format: str, *args: object) -> None:  # noqa: A002
                return

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.port = self._server.server_port
        self.base_url = f"http://127.0.0.1:{self.port}/v1"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def queue_json(self, status_code: int, payload: dict[str, object]) -> None:
        with self._lock:
            self._responses.append(
                (status_code, "application/json", json.dumps(payload).encode("utf-8"))
            )

    def queue_bytes(
        self, status_code: int, content_type: str, data: bytes
    ) -> None:
        with self._lock:
            self._responses.append((status_code, content_type, data))

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()


def _install_fake_piper(
    monkeypatch: pytest.MonkeyPatch,
) -> list[dict[str, str]]:
    import app.main as app_main
    from app.speech.piper_tts import PiperLocalTts
    from app.speech.pipeline import SpeechPipeline
    from app.speech.wav_utils import WavAudioClip

    calls: list[dict[str, str]] = []

    def _fake_synth(text: str, voice_name: str) -> WavAudioClip:
        calls.append({"text": text, "voice_name": voice_name})
        return WavAudioClip(
            wav_bytes=_make_stub_wav(sample_rate=22_050),
            sample_rate=22_050,
            channels=1,
        )

    monkeypatch.setattr(
        app_main,
        "_speech",
        SpeechPipeline(piper_tts=PiperLocalTts(synthesizer=_fake_synth)),
    )
    return calls


def _drain_audio_command(ws: object) -> list[dict[str, object]]:
    messages: list[dict[str, object]] = []
    while True:
        msg = ws.receive_json()  # type: ignore[attr-defined]
        messages.append(msg)
        if msg.get("type") == "ui.state_update" and msg.get("state") == "standby":
            return messages


def test_ws_audio_stream_groq_whisper_code_switched_router_and_offline_piper_ar(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import base64
    import io
    import wave

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    code_switched = "افتح Safari وشوف الـ calendar"
    stt_stub.queue_json(200, {"text": code_switched, "language": "arabic"})
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("open_application", {"app_name": "Safari"}),
    )

    pcm_bytes = _build_pcm16_samples(640)
    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "gpt-4o",
                        "base_url": None,
                        "api_key": "sk-vision",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt-secret",
                    },
                    "tts": {
                        "provider": "piper",
                        "voice": "auto",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-ar-1",
                    "audio_base64": base64.b64encode(pcm_bytes).decode("ascii"),
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                    "voiceprint_score": 0.91,
                }
            )
            messages = _drain_audio_command(ws)
    finally:
        stt_stub.close()
        llm_stub.close()

    # Verify Groq Whisper request & multilingual/code-switching multipart payload
    assert len(stt_stub.requests) == 1
    stt_req = stt_stub.requests[0]
    assert stt_req["auth"] == "Bearer gsk-stt-secret"
    assert stt_req["path"] == "/v1/audio/transcriptions"
    multipart = stt_req["multipart"]
    assert isinstance(multipart, dict)
    assert multipart["model"] == b"whisper-large-v3-turbo"
    assert multipart["response_format"] == b"verbose_json"
    assert "language" not in multipart
    with wave.open(io.BytesIO(multipart["file"]), "rb") as uploaded_wav:
        assert uploaded_wav.getframerate() == 16000
        assert uploaded_wav.getnchannels() == 1
        assert uploaded_wav.getsampwidth() == 2
        assert uploaded_wav.readframes(len(pcm_bytes) // 2) == pcm_bytes

    # Verify HUD streams transcript & active thinking state while Router runs
    state_updates = [m for m in messages if m["type"] == "ui.state_update"]
    assert [s["state"] for s in state_updates] == [
        "listening",
        "thinking",
        "acting",
        "standby",
    ]
    assert state_updates[1]["transcript"] == code_switched

    # Verify offline Piper selected Arabic MSA voice ar_JO-kareem-medium
    assert len(piper_calls) == 1
    assert piper_calls[0]["voice_name"] == "ar_JO-kareem-medium"

    audio_reply = next(m for m in messages if m["type"] == "audio.reply")
    assert audio_reply["id"] == "aud-ar-1"
    assert audio_reply["engine"] == "piper"
    assert audio_reply["voice_id"] == "ar_JO-kareem-medium"
    assert audio_reply["fallback_used"] is False
    decoded_wav = base64.b64decode(audio_reply["audio_base64"])
    assert decoded_wav.startswith(b"RIFF")
    assert b"WAVE" in decoded_wav[:16]

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["id"] == "aud-ar-1"
    assert result["transcript"] == code_switched
    assert result["handled_by"] == "router"
    assert result["tool_name"] == "open_application"
    assert result["tts_engine"] == "piper"
    assert result["tts_fallback_used"] is False


def test_ws_audio_stream_openai_whisper_english_fast_path_and_piper_en(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import base64

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    stt_stub.queue_json(200, {"text": "Who created you?", "language": "english"})

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "stt": {
                        "provider": "openai",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "sk-openai-stt-secret",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-en-fp",
                    "audio_base64": base64.b64encode(_build_pcm16_samples()).decode("ascii"),
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                }
            )
            messages = _drain_audio_command(ws)
    finally:
        stt_stub.close()

    assert len(piper_calls) == 1
    assert piper_calls[0]["voice_name"] == "en_US-lessac-medium"
    assert "Abdelhamid Alm-eldeen" in piper_calls[0]["text"]

    result = next(m for m in messages if m["type"] == "command.result")
    assert result["handled_by"] == "fast_path"
    assert result["action"] == "creator_attribution"
    assert result["language"] == "en"
    assert result["tts_engine"] == "piper"


@pytest.mark.parametrize("cloud_provider", ["openai_tts", "elevenlabs"])
def test_ws_optional_cloud_tts_succeeds_and_falls_back_to_piper_on_failure(
    monkeypatch: pytest.MonkeyPatch,
    cloud_provider: str,
) -> None:
    import base64

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    tts_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    # Command 1: Cloud TTS succeeds
    stt_stub.queue_json(200, {"text": "What is my schedule?", "language": "english"})
    llm_stub.queue_response(200, _chat_text_response("You have one meeting at 10 AM."))
    if cloud_provider == "openai_tts":
        tts_stub.queue_bytes(200, "audio/wav", _make_stub_wav(24_000))
    else:
        tts_stub.queue_bytes(200, "application/octet-stream", _build_pcm16_samples(220))

    # Command 2: Cloud TTS returns 503 -> zero retries, falls back to offline Piper
    stt_stub.queue_json(200, {"text": "Read my messages", "language": "english"})
    llm_stub.queue_response(200, _chat_text_response("No unread messages."))
    tts_stub.queue_json(503, {"error": "upstream unavailable"})

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router",
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "gpt-4o",
                        "base_url": None,
                        "api_key": "sk-vision",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt",
                    },
                    "tts": {
                        "provider": cloud_provider,
                        "voice": "nova" if cloud_provider == "openai_tts" else "voice123",
                        "model": "tts-1" if cloud_provider == "openai_tts" else "eleven_multilingual_v2",
                        "base_url": tts_stub.base_url,
                        "api_key": f"sk-{cloud_provider}-secret",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            payload_b64 = base64.b64encode(_build_pcm16_samples()).decode("ascii")
            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-cloud-ok",
                    "audio_base64": payload_b64,
                }
            )
            ok_msgs = _drain_audio_command(ws)

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-cloud-fallback",
                    "audio_base64": payload_b64,
                }
            )
            fb_msgs = _drain_audio_command(ws)
    finally:
        stt_stub.close()
        tts_stub.close()
        llm_stub.close()

    # Exact 2 Cloud TTS hits total (1 ok + 1 failed with 0 retries)
    assert len(tts_stub.requests) == 2
    if cloud_provider == "elevenlabs":
        assert tts_stub.requests[0]["xi_api_key"] == f"sk-{cloud_provider}-secret"
    else:
        assert tts_stub.requests[0]["auth"] == f"Bearer sk-{cloud_provider}-secret"

    ok_audio = next(m for m in ok_msgs if m["type"] == "audio.reply")
    assert ok_audio["engine"] == cloud_provider
    assert ok_audio["fallback_used"] is False
    assert base64.b64decode(ok_audio["audio_base64"]).startswith(b"RIFF")

    fb_audio = next(m for m in fb_msgs if m["type"] == "audio.reply")
    assert fb_audio["engine"] == "piper"
    assert fb_audio["fallback_used"] is True
    assert len(piper_calls) == 1
    assert piper_calls[0]["voice_name"] == "en_US-lessac-medium"

    fb_result = next(m for m in fb_msgs if m["type"] == "command.result")
    assert fb_result["tts_engine"] == "piper"
    assert fb_result["tts_fallback_used"] is True


def test_ws_cloud_tts_offline_port_falls_back_to_local_piper(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import base64

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    stt_stub.queue_json(200, {"text": "أهلا", "language": "arabic"})
    llm_stub.queue_response(200, _chat_text_response("مرحبًا بك."))

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router",
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "gpt-4o",
                        "base_url": None,
                        "api_key": "sk-vision",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt",
                    },
                    "tts": {
                        "provider": "openai_tts",
                        "voice": "alloy",
                        "base_url": _closed_localhost_url(),
                        "api_key": "sk-openai-offline",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-offline-tts",
                    "audio_base64": base64.b64encode(_build_pcm16_samples()).decode("ascii"),
                }
            )
            messages = _drain_audio_command(ws)
    finally:
        stt_stub.close()
        llm_stub.close()

    audio_reply = next(m for m in messages if m["type"] == "audio.reply")
    assert audio_reply["engine"] == "piper"
    assert audio_reply["fallback_used"] is True
    assert audio_reply["voice_id"] == "ar_JO-kareem-medium"
    assert len(piper_calls) == 1


@pytest.mark.parametrize(
    ("status_or_offline", "expected_code"),
    [
        ("missing_key", "stt_not_configured"),
        (401, "stt_auth_failed"),
        (429, "stt_rate_limited"),
        (503, "stt_network_error"),
        ("closed_port", "stt_network_error"),
    ],
)
def test_ws_cloud_stt_failures_speak_via_local_piper_without_retry_or_replay(
    monkeypatch: pytest.MonkeyPatch,
    status_or_offline: int | str,
    expected_code: str,
) -> None:
    import base64

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    secret_key = "gsk-must-not-leak-stt-key"
    if isinstance(status_or_offline, int):
        stt_stub.queue_json(
            status_or_offline,
            {"error": {"message": f"failed with key {secret_key}"}},
        )

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": (
                            _closed_localhost_url()
                            if status_or_offline == "closed_port"
                            else stt_stub.base_url
                        ),
                        "api_key": None if status_or_offline == "missing_key" else secret_key,
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            audio_b64 = base64.b64encode(_build_pcm16_samples()).decode("ascii")
            ws.send_json(
                {"type": "audio.command_stream", "id": "aud-err", "audio_base64": audio_b64}
            )
            err_msgs = _drain_audio_command(ws)

            # Recover STT config and issue a NEW command: verify failed command is never replayed
            stt_stub.queue_json(200, {"text": "Who created you?", "language": "english"})
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": secret_key,
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}
            ws.send_json(
                {"type": "audio.command_stream", "id": "aud-next", "audio_base64": audio_b64}
            )
            next_msgs = _drain_audio_command(ws)
    finally:
        stt_stub.close()
        llm_stub.close()

    # Router never called for failed STT nor for Fast-Path second command
    assert len(llm_stub.requests) == 0
    if isinstance(status_or_offline, int):
        # 1 failed request + 1 recovered request = zero retries
        assert len(stt_stub.requests) == 2
    else:
        assert len(stt_stub.requests) == 1

    err_result = next(m for m in err_msgs if m["type"] == "command.result")
    assert err_result["handled_by"] == "error"
    assert err_result["action"] == "stt_error"
    assert err_result["error_code"] == expected_code
    assert err_result["tts_engine"] == "piper"
    assert secret_key not in err_result["reply"]

    err_audio = next(m for m in err_msgs if m["type"] == "audio.reply")
    assert err_audio["engine"] == "piper"
    assert len(piper_calls) == 2

    next_result = next(m for m in next_msgs if m["type"] == "command.result")
    assert next_result["id"] == "aud-next"
    assert next_result["action"] == "creator_attribution"


def test_piper_tashkeel_diacritizer_restores_arabic_diacritics() -> None:
    import re
    from piper_tts.tashkeel import TashkeelDiacritizer

    diacritizer = TashkeelDiacritizer()
    diacritized = diacritizer("تم فتح التطبيق بنجاح", taskeen_threshold=0.8)
    assert re.search(r"[\u064B-\u065F]", diacritized) is not None


def test_ws_security_abort_cancels_inflight_audio_command(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import asyncio
    import base64
    import app.main as app_main
    from app.speech.piper_tts import PiperLocalTts
    from app.speech.pipeline import SpeechPipeline

    from app.speech.wav_utils import WavAudioClip

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    class _HangingSttClient:
        async def transcribe(self, *args: object, **kwargs: object) -> object:
            await asyncio.sleep(30)
            raise AssertionError("should be cancelled")

    monkeypatch.setattr(
        app_main,
        "_speech",
        SpeechPipeline(
            stt_client=_HangingSttClient(),  # type: ignore[arg-type]
            piper_tts=PiperLocalTts(
                synthesizer=lambda t, v: WavAudioClip(
                    wav_bytes=_make_stub_wav(), sample_rate=22_050, channels=1
                )
            ),
        ),
    )

    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json(
            {
                "type": "audio.command_stream",
                "id": "aud-abort",
                "audio_base64": base64.b64encode(_build_pcm16_samples()).decode("ascii"),
            }
        )
        # Receive initial listening update
        first_msg = ws.receive_json()
        assert first_msg == {
            "type": "ui.state_update",
            "state": "listening",
            "transcript": "",
            "detail": "Transcribing...",
        }

        ws.send_json({"type": "security.abort", "id": "abort-aud-1", "reason": "kill_switch"})
        standby_msg = ws.receive_json()
        abort_result = ws.receive_json()
        assert standby_msg["type"] == "ui.state_update"
        assert standby_msg["state"] == "standby"
        assert abort_result["type"] == "command.result"
        assert abort_result["id"] == "abort-aud-1"
        assert abort_result["aborted"] is True


def test_ws_english_dominant_code_switched_prefers_en_despite_arabic_whisper_hint(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import base64

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    stt_stub.queue_json(
        200,
        {
            "text": "Open Safari and check my calendar من فضلك",
            "language": "arabic",
        },
    )
    llm_stub.queue_response(200, _chat_text_response("Opening Safari now."))

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-en-dom",
                    "audio_base64": base64.b64encode(_build_pcm16_samples()).decode("ascii"),
                }
            )
            messages = _drain_audio_command(ws)
    finally:
        stt_stub.close()
        llm_stub.close()

    assert len(piper_calls) == 1
    assert piper_calls[0]["voice_name"] == "en_US-lessac-medium"
    result = next(m for m in messages if m["type"] == "command.result")
    assert result["language"] == "en"


def test_ws_unexpected_piper_error_does_not_hang_ipc_session(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import base64
    import app.main as app_main
    from app.speech.piper_tts import PiperLocalTts
    from app.speech.pipeline import SpeechPipeline
    from app.speech.wav_utils import WavAudioClip

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    def _exploding_synth(text: str, voice_name: str) -> WavAudioClip:
        raise OSError("onnxruntime shared library failed to load")

    monkeypatch.setattr(
        app_main,
        "_speech",
        SpeechPipeline(piper_tts=PiperLocalTts(synthesizer=_exploding_synth)),
    )
    stt_stub = _StubSpeechHttpServer()
    stt_stub.queue_json(200, {"text": "Who created you?", "language": "english"})

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "aud-piper-err",
                    "audio_base64": base64.b64encode(_build_pcm16_samples()).decode("ascii"),
                }
            )
            messages = _drain_audio_command(ws)
    finally:
        stt_stub.close()

    assert not any(m["type"] == "audio.reply" for m in messages)
    result = next(m for m in messages if m["type"] == "command.result")
    assert result["id"] == "aud-piper-err"
    assert "Abdelhamid Alm-eldeen" in result["reply"]
    assert messages[-1]["type"] == "ui.state_update"
    assert messages[-1]["state"] == "standby"


def test_ws_arabic_with_multiword_english_app_prefers_arabic(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import base64

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    # 1) Equal Arabic/Latin words ("افتح Safari") with Whisper guessing "english"
    stt_stub.queue_json(200, {"text": "افتح Safari", "language": "english"})
    llm_stub.queue_response(
        200, _chat_tool_call_response("open_application", {"app_name": "Safari"})
    )

    # 2) Multi-word English app name in an Arabic Command ("افتح Visual Studio Code")
    stt_stub.queue_json(
        200, {"text": "افتح Visual Studio Code", "language": "english"}
    )
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "open_application", {"app_name": "Visual Studio Code"}
        ),
    )

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            payload_b64 = base64.b64encode(_build_pcm16_samples()).decode("ascii")
            ws.send_json(
                {"type": "audio.command_stream", "id": "aud-tie-ar", "audio_base64": payload_b64}
            )
            tie_msgs = _drain_audio_command(ws)

            ws.send_json(
                {"type": "audio.command_stream", "id": "aud-vscode-ar", "audio_base64": payload_b64}
            )
            vscode_msgs = _drain_audio_command(ws)
    finally:
        stt_stub.close()
        llm_stub.close()

    tie_result = next(m for m in tie_msgs if m["type"] == "command.result")
    assert tie_result["language"] == "ar"
    assert tie_result["reply"] == "جاري تنفيذ الأمر."
    assert piper_calls[0]["voice_name"] == "ar_JO-kareem-medium"

    vscode_result = next(m for m in vscode_msgs if m["type"] == "command.result")
    assert vscode_result["language"] == "ar"
    assert vscode_result["reply"] == "جاري تنفيذ الأمر."
    assert piper_calls[1]["voice_name"] == "ar_JO-kareem-medium"


def test_piper_local_tts_resolves_voices_dir_and_raises_clear_error_when_missing(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import asyncio
    from app.speech.config import SpeechError
    from app.speech.piper_tts import PiperLocalTts, resolve_voices_dir

    custom_dir = tmp_path / "voices"
    custom_dir.mkdir()
    monkeypatch.setenv("ULTRON_PIPER_VOICES_DIR", str(custom_dir))
    assert resolve_voices_dir() == custom_dir

    tts = PiperLocalTts(voices_dir=custom_dir)
    with pytest.raises(SpeechError) as exc_info:
        asyncio.run(tts.synthesize("Hello ULTRON", language="en"))
    assert exc_info.value.code == "tts_error"
    assert "en_US-lessac-medium" in exc_info.value.detail

    # Having .onnx without .onnx.json must also raise SpeechError instead of FileNotFoundError
    (custom_dir / "en_US-lessac-medium.onnx").write_bytes(b"not-a-model")
    with pytest.raises(SpeechError) as missing_cfg_exc:
        asyncio.run(tts.synthesize("Hello ULTRON", language="en"))
    assert missing_cfg_exc.value.code == "tts_error"


def test_ws_security_abort_cancels_inflight_loop_and_clears_pending_queue(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import asyncio
    import app.main as app_main

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    # Second queued command would call LLM if queue were NOT cleared on security.abort.
    executed_requests: list[str] = []

    class _InterruptibleRouter:
        async def handle_command(
            self,
            text: str,
            _cfg: object,
            *,
            detected_language: str | None = None,
        ) -> object:
            executed_requests.append(text)
            if "hang" in text:
                await asyncio.sleep(30)
            return app_main._router.handle_command(
                text, _cfg, detected_language=detected_language  # type: ignore[arg-type]
            )

    monkeypatch.setattr(app_main, "_router", _InterruptibleRouter())
    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        # 1. Start hanging command (blocks in active router/LLM loop)
        ws.send_json({"type": "command.execute", "id": "cmd-hang", "text": "hang forever"})
        listening = ws.receive_json()
        thinking = ws.receive_json()
        assert listening["state"] == "listening"
        assert thinking["state"] == "thinking"

        # 2. Enqueue follow-up commands while cmd-hang is active
        ws.send_json(
            {"type": "command.execute", "id": "cmd-queued-1", "text": "Who created you?"}
        )
        ws.send_json(
            {"type": "command.execute", "id": "cmd-queued-2", "text": "من صنعك؟"}
        )

        # 3. Fire Kill Switch security.abort -> must cancel cmd-hang AND clear pending queue
        ws.send_json(
            {"type": "security.abort", "id": "abort-q-1", "reason": "kill_switch"}
        )
        standby_msg = ws.receive_json()
        abort_result = ws.receive_json()
        assert standby_msg["type"] == "ui.state_update"
        assert standby_msg["state"] == "standby"
        assert abort_result["type"] == "command.result"
        assert abort_result["id"] == "abort-q-1"
        assert abort_result["aborted"] is True

        # Queued commands must NEVER have started
        assert executed_requests == ["hang forever"]


def test_ws_multi_step_tool_plan_cancels_remaining_steps_on_confirmation_timeout_and_reports_completed(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    stub.queue_response(
        200,
        {
            "id": "chatcmpl-multi-step",
            "object": "chat.completion",
            "created": 1700000000,
            "model": "gpt-4o-mini",
            "choices": [
                {
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [
                            {
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "open_application",
                                    "arguments": json.dumps({"app_name": "Safari"}),
                                },
                            },
                            {
                                "id": "call_2",
                                "type": "function",
                                "function": {
                                    "name": "trash_file",
                                    "arguments": json.dumps({"path": "~/Desktop/secret.txt"}),
                                },
                            },
                            {
                                "id": "call_3",
                                "type": "function",
                                "function": {
                                    "name": "open_application",
                                    "arguments": json.dumps({"app_name": "Notes"}),
                                },
                            },
                        ],
                    },
                    "finish_reason": "tool_calls",
                }
            ],
        },
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "openai",
                        "model": "router-fast-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-router-secret-123",
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "vision-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-vision-secret-456",
                    },
                    "capabilities": {"os_tool_bridge": True},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-multi-1",
                    "text": "Open Safari, trash secret.txt, then open Notes",
                }
            )

            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"

            # Step 1: Safe open_application
            req1 = ws.receive_json()
            assert req1["type"] == "os.tool_request"
            assert req1["tool_name"] == "open_application"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req1["request_id"],
                    "status": "executed",
                    "summary": "Opened Safari",
                    "completed_steps": ["Opened Safari"],
                }
            )

            # Step 2: Sensitive trash_file times out at Rust Confirmation Gate
            req2 = ws.receive_json()
            assert req2["type"] == "os.tool_request"
            assert req2["tool_name"] == "trash_file"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req2["request_id"],
                    "status": "timed_out",
                    "summary": "Confirmation timed out for trash_file",
                    "completed_steps": ["Opened Safari"],
                }
            )

            # Step 3 (open_application Notes) MUST NEVER be requested!
            final_messages = [ws.receive_json(), ws.receive_json(), ws.receive_json()]
            tool_requests_after = [
                m for m in final_messages if m.get("type") == "os.tool_request"
            ]
            assert tool_requests_after == []

            results = [m for m in final_messages if m.get("type") == "command.result"]
            assert len(results) == 1
            res = results[0]
            assert res["id"] == "cmd-multi-1"
            assert res["aborted"] is True
            assert res["error_code"] == "confirmation_timed_out"
            assert "Opened Safari" in res["reply"]
    finally:
        stub.close()


def test_ws_category_lock_and_confirmed_sensitive_execution_flow(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    stub = _StubLlmServer()
    stub.queue_response(
        200,
        _chat_tool_call_response(
            "send_message",
            {"channel": "imessage", "recipient": "Bob", "body": "Running late"},
        ),
    )
    stub.queue_response(
        200,
        _chat_tool_call_response("trash_file", {"path": "~/Desktop/secret.txt"}),
    )
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "fast_router": {
                        "provider": "openai",
                        "model": "router-fast-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-router-secret-123",
                    },
                    "vision_computer_use": {
                        "provider": "openai",
                        "model": "vision-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-vision-secret-456",
                    },
                    "capabilities": {"os_tool_bridge": True},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1. Sensitive action confirmed by Owner
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-confirm-ok",
                    "text": "Send message to Bob",
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req = ws.receive_json()
            assert req["type"] == "os.tool_request"
            assert req["tool_name"] == "send_message"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req["request_id"],
                    "status": "executed",
                    "summary": "Sent message to Bob",
                    "completed_steps": ["Sent message to Bob"],
                    "confirmed_by": "hud_button",
                    "touch_id_verified": True,
                }
            )
            tail = [ws.receive_json(), ws.receive_json(), ws.receive_json()]
            res_ok = next(m for m in tail if m.get("type") == "command.result")
            assert res_ok["aborted"] is False
            assert "Sent message to Bob" in res_ok["reply"]

            # 2. Category Lock blocks execution deterministically
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-locked",
                    "text": "Trash secret.txt",
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_lock = ws.receive_json()
            assert req_lock["type"] == "os.tool_request"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_lock["request_id"],
                    "status": "category_locked",
                    "category": "file_deletion",
                    "summary": "File Deletion is disabled by Category Lock.",
                    "completed_steps": [],
                }
            )
            tail_lock = [ws.receive_json(), ws.receive_json(), ws.receive_json()]
            res_lock = next(m for m in tail_lock if m.get("type") == "command.result")
            assert res_lock["error_code"] == "category_locked"
            assert "File Deletion" in res_lock["reply"]
    finally:
        stub.close()








