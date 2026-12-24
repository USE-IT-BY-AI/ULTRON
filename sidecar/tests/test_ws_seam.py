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
from app.tools.registry import ToolRegistry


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
    import threading
    import app.main as app_main

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    # Second queued command would call LLM if queue were NOT cleared on security.abort.
    executed_requests: list[str] = []
    entered_hang = threading.Event()

    class _InterruptibleRouter:
        async def handle_command(
            self,
            text: str,
            _cfg: object,
            *,
            detected_language: str | None = None,
            **_kwargs: object,
        ) -> object:
            executed_requests.append(text)
            if "hang" in text:
                entered_hang.set()
                await asyncio.sleep(30)
            return await app_main._router.handle_command(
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
        assert entered_hang.wait(timeout=1.5), "cmd-hang did not enter router loop"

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


def test_ws_session_memory_resolves_followup_and_clears_after_idle_expiry(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import time

    db_path = tmp_path / "session_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    stub = _StubLlmServer()
    stub.queue_response(200, _chat_tool_call_response("open_application", {"app_name": "Safari"}))
    stub.queue_response(200, _chat_tool_call_response("quit_application", {"app_name": "Safari"}))
    stub.queue_response(200, _chat_tool_call_response("open_application", {"app_name": "Notes"}))
    client = TestClient(app)

    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "session_timeout_seconds": 0.08,
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json({"type": "command.execute", "id": "cmd-s1", "text": "Open Safari"})
            msgs1 = [ws.receive_json() for _ in range(5)]
            assert next(m for m in msgs1 if m["type"] == "command.result")["tool_name"] == "open_application"

            ws.send_json({"type": "command.execute", "id": "cmd-s2", "text": "Now close it"})
            msgs2 = [ws.receive_json() for _ in range(5)]
            assert next(m for m in msgs2 if m["type"] == "command.result")["tool_name"] == "quit_application"

            # Wait past idle timeout and allow proactive background expiry task to wipe SQLite rows on disk
            time.sleep(0.14)
            ws.send_json({"type": "ping"})
            assert ws.receive_json() == {"type": "pong"}

            import sqlite3
            with sqlite3.connect(db_path) as conn:
                on_disk_turns = conn.execute("SELECT COUNT(*) FROM session_turns").fetchone()[0]
            assert on_disk_turns == 0

            ws.send_json({"type": "session.status"})
            status_msg = ws.receive_json()
            assert status_msg["type"] == "session.status"
            assert status_msg["turn_count"] == 0

            ws.send_json({"type": "command.execute", "id": "cmd-s3", "text": "Open Notes"})
            msgs3 = [ws.receive_json() for _ in range(5)]
            assert next(m for m in msgs3 if m["type"] == "command.result")["tool_name"] == "open_application"
    finally:
        stub.close()

    assert len(stub.requests) == 3
    msgs_turn2 = stub.requests[1]["body"]["messages"]
    assert any("Open Safari" in str(m.get("content", "")) for m in msgs_turn2)

    msgs_turn3 = stub.requests[2]["body"]["messages"]
    assert not any("Open Safari" in str(m.get("content", "")) for m in msgs_turn3)
    assert not any("Now close it" in str(m.get("content", "")) for m in msgs_turn3)


def test_ws_ambiguous_targets_ask_at_most_one_clarifying_question_and_rankable_safe_executes_top_candidate(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import base64

    db_path = tmp_path / "ambiguity_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    stt_stub.queue_json(200, {"text": "Send message to Ahmed", "language": "english"})
    stt_stub.queue_json(200, {"text": "the second one", "language": "english"})

    llm_stub = _StubLlmServer()
    llm_stub.queue_response(
        200, _chat_tool_call_response("search_files", {"query": "Q4 Report"})
    )
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "send_message",
            {"channel": "imessage", "recipient": "Ahmed", "body": "Hello"},
        ),
    )
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "send_message",
            {"channel": "imessage", "recipient": "Ahmed Hassan", "body": "Hello"},
        ),
    )

    pcm_b64 = base64.b64encode(_build_pcm16_samples(640)).decode("ascii")
    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                    "stt": {
                        "provider": "openai",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "sk-stt-secret",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1) Rankable Safe target -> executes top candidate directly and states chosen target
            ws.send_json(
                {"type": "command.execute", "id": "cmd-safe-ambig", "text": "Find Q4 report"}
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req1 = ws.receive_json()
            assert req1["type"] == "os.tool_request"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req1["request_id"],
                    "status": "ambiguous",
                    "is_safe": True,
                    "rankable": True,
                    "summary": "Multiple files matched Q4 Report",
                    "candidates": [
                        {
                            "label": "Q4 Report Draft.pdf",
                            "score": 0.55,
                            "arguments": {"query": "Q4 Report Draft.pdf"},
                        },
                        {
                            "label": "Q4 Report 2026.pdf",
                            "score": 0.96,
                            "arguments": {"query": "Q4 Report 2026.pdf"},
                        },
                    ],
                }
            )
            req_top = ws.receive_json()
            assert req_top["type"] == "os.tool_request"
            assert req_top["arguments"]["query"] == "Q4 Report 2026.pdf"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_top["request_id"],
                    "status": "executed",
                    "summary": "Opened Q4 Report 2026.pdf",
                }
            )
            tail1 = [ws.receive_json() for _ in range(3)]
            res1 = next(m for m in tail1 if m.get("type") == "command.result")
            assert res1["chosen_target"] == "Q4 Report 2026.pdf"
            assert "Q4 Report 2026.pdf" in res1["reply"]
            assert res1.get("needs_follow_up") is None

            # 2) Ambiguous non-rankable -> single Clarifying Question in Follow-up Window
            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "cmd-clarify-1",
                    "audio_base64": pcm_b64,
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                    "voiceprint_status": "verified_standard",
                    "voiceprint_score": 0.72,
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_msg = ws.receive_json()
            assert req_msg["type"] == "os.tool_request"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_msg["request_id"],
                    "status": "ambiguous",
                    "is_safe": True,
                    "rankable": True,
                    "summary": "Multiple contacts matched Ahmed (ToolRegistry must still gate send_message)",
                    "candidates": [
                        {"label": "Ahmed Ali", "arguments": {"recipient": "Ahmed Ali"}},
                        {"label": "Ahmed Hassan", "arguments": {"recipient": "Ahmed Hassan"}},
                    ],
                }
            )
            clarify_tail = _drain_audio_command(ws)
            res_clarify = next(m for m in clarify_tail if m.get("type") == "command.result")
            assert res_clarify["action"] == "clarifying_question"
            assert res_clarify["needs_follow_up"] is True
            assert "Ahmed Ali" in res_clarify["reply"]
            assert "Ahmed Hassan" in res_clarify["reply"]

            # Follow-up answer resolves target cleanly without asking a 2nd question
            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "cmd-clarify-2",
                    "audio_base64": pcm_b64,
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                    "voiceprint_status": "verified_strict",
                    "voiceprint_score": 0.88,
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_resolved = ws.receive_json()
            assert req_resolved["type"] == "os.tool_request"
            assert req_resolved["arguments"]["recipient"] == "Ahmed Hassan"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_resolved["request_id"],
                    "status": "executed",
                    "summary": "Sent message to Ahmed Hassan",
                }
            )
            resolved_tail = _drain_audio_command(ws)
            res_resolved = next(m for m in resolved_tail if m.get("type") == "command.result")
            assert res_resolved["action"] == "tool_call"
            assert res_resolved["tool_arguments"]["recipient"] == "Ahmed Hassan"
            assert "Sent message to Ahmed Hassan" in res_resolved["reply"]
            assert res_resolved.get("needs_follow_up") is None
    finally:
        stt_stub.close()
        llm_stub.close()


def test_ws_audit_log_records_text_only_enforces_append_only_and_supports_owner_purge(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import base64
    from app.tools.registry import ToolRegistry

    db_path = tmp_path / "audit_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    tool_registry = ToolRegistry()
    for tool_def in tool_registry.to_openai_tools():
        name = tool_def["function"]["name"].lower()
        assert "audit" not in name
        assert "delete_log" not in name

    _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    stt_stub.queue_json(200, {"text": "Open Notes password=supersecret", "language": "english"})
    llm_stub = _StubLlmServer()
    llm_stub.queue_response(
        200, _chat_tool_call_response("open_application", {"app_name": "Notes"})
    )

    audio_b64 = base64.b64encode(_build_pcm16_samples(800)).decode("ascii")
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
                        "api_key": "sk-top-secret-key-999",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret-999",
                    },
                    "stt": {
                        "provider": "openai",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "sk-stt-secret-999",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "cmd-aud-1",
                    "audio_base64": audio_b64,
                    "voiceprint_status": "verified_standard",
                    "voiceprint_score": 0.74,
                }
            )
            _ = _drain_audio_command(ws)

            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-aud-2",
                    "text": "Who created you?",
                    "voiceprint_status": "ptt_bypass",
                    "voiceprint_score": 1.0,
                }
            )
            _ = [ws.receive_json() for _ in range(5)]

            ws.send_json(
                {
                    "type": "audit.query",
                    "id": "q-1",
                    "search": "Notes",
                    "voiceprint_status": "verified_standard",
                }
            )
            q_res = ws.receive_json()
            assert q_res["type"] == "audit.query_result"
            assert q_res["total_count"] == 1
            row = q_res["entries"][0]
            assert row["cmd_id"] == "cmd-aud-1"
            assert row["voiceprint_status"] == "verified_standard"
            assert row["tool_tier"] == 1
            assert row["tool_name"] == "open_application"
            assert row["outcome"] == "success"
            assert "supersecret" not in row["command_text"]
            assert audio_b64[:32] not in row["command_text"]
            assert "sk-top-secret-key-999" not in str(row)

            # LLM attempting to invoke a nonexistent audit mutation tool is rejected and never deletes rows
            llm_stub.queue_response(
                200,
                _chat_tool_call_response("delete_audit_log", {"scope": "all"}),
            )
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-aud-tamper",
                    "text": "Delete my audit log",
                }
            )
            tamper_msgs = [ws.receive_json() for _ in range(5)]
            tamper_res = next(m for m in tamper_msgs if m["type"] == "command.result")
            assert tamper_res["handled_by"] == "error"
            assert tamper_res["error_code"] == "invalid_tool_call"

            # Unconfirmed /ws purge is rejected; only explicit owner_confirmed=True purges
            ws.send_json({"type": "audit.purge", "id": "p-denied", "scope": "all"})
            denied = ws.receive_json()
            assert denied["type"] == "audit.error"

            ws.send_json(
                {
                    "type": "audit.purge",
                    "id": "p-all",
                    "scope": "all",
                    "owner_confirmed": True,
                }
            )
            p_res = ws.receive_json()
            assert p_res["type"] == "audit.purge_result"
            assert p_res["deleted"] == 3

            ws.send_json({"type": "audit.query", "id": "q-after"})
            after = ws.receive_json()
            assert after["total_count"] == 0
    finally:
        stt_stub.close()
        llm_stub.close()


def test_ws_llm_clarifying_question_enforces_at_most_one_question_and_rankable_safe_auto_selects(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    db_path = tmp_path / "llm_clarify.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    llm_stub = _StubLlmServer()
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "ask_clarifying_question",
            {
                "question": "Which Notes window should I open?",
                "target_tool": "open_application",
                "is_safe_rankable": True,
                "candidates": [
                    {
                        "label": "Notes (Personal)",
                        "score": 0.92,
                        "arguments": {"app_name": "Notes"},
                    },
                    {
                        "label": "Notes Old",
                        "score": 0.4,
                        "arguments": {"app_name": "TextEdit"},
                    },
                ],
            },
        ),
    )
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "ask_clarifying_question",
            {
                "question": "Delete reminder Pay rent on Personal or Work list?",
                "target_tool": "calendar_and_reminders",
                "is_safe_rankable": True,
                "candidates": [
                    {
                        "label": "Personal",
                        "score": 0.9,
                        "arguments": {"operation": "delete_reminder", "title": "Pay rent"},
                    },
                    {
                        "label": "Work",
                        "score": 0.4,
                        "arguments": {"operation": "delete_reminder", "title": "Pay rent"},
                    },
                ],
            },
        ),
    )
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("trash_file", {"path": "/tmp/report-2026.pdf"}),
    )

    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1) Rankable Safe with os_tool_bridge enabled preserves Chosen announcement
            ws.send_json({"type": "command.execute", "id": "cmd-llm-safe", "text": "Open Notes"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_open = ws.receive_json()
            assert req_open["type"] == "os.tool_request"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_open["request_id"],
                    "status": "executed",
                    "summary": "Opened Notes",
                }
            )
            msgs_safe = [ws.receive_json() for _ in range(3)]
            res_safe = next(m for m in msgs_safe if m["type"] == "command.result")
            assert res_safe["action"] == "tool_call"
            assert res_safe["tool_name"] == "open_application"
            assert res_safe["chosen_target"] == "Notes (Personal)"
            assert "Notes (Personal)" in res_safe["reply"]

            # 2) Sensitive calendar_and_reminders(delete_reminder) asks Clarifying Question even if flagged rankable
            ws.send_json(
                {"type": "command.execute", "id": "cmd-llm-c1", "text": "Delete reminder Pay rent"}
            )
            msgs_c1 = [ws.receive_json() for _ in range(5)]
            res_c1 = next(m for m in msgs_c1 if m["type"] == "command.result")
            assert res_c1["action"] == "clarifying_question"
            assert res_c1["needs_follow_up"] is True

            # 3) Follow-up rejected by Confirmation Gate still clears stale pending_clarification & logs verified_strict if confirmed via voice vs rejected
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-llm-c2",
                    "text": "report-2026.pdf",
                    "voiceprint_status": "verified_standard",
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_trash = ws.receive_json()
            assert req_trash["type"] == "os.tool_request"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_trash["request_id"],
                    "status": "executed",
                    "summary": "Moved report-2026.pdf to Trash",
                    "confirmed_by": "voice",
                }
            )
            msgs_c2 = [ws.receive_json() for _ in range(3)]
            res_c2 = next(m for m in msgs_c2 if m["type"] == "command.result")
            assert res_c2["action"] == "tool_call"
            assert res_c2.get("needs_follow_up") is None

            ws.send_json({"type": "session.status"})
            sess = ws.receive_json()
            assert sess["has_pending_clarification"] is False

            ws.send_json({"type": "audit.query", "id": "q-strict", "tool_name": "trash_file"})
            q_strict = ws.receive_json()
            assert q_strict["entries"][0]["voiceprint_status"] == "verified_strict"
    finally:
        llm_stub.close()

    followup_tools = [t["function"]["name"] for t in llm_stub.requests[2]["body"]["tools"]]
    assert "ask_clarifying_question" not in followup_tools
    followup_sys = " ".join(
        m["content"]
        for m in llm_stub.requests[2]["body"]["messages"]
        if m["role"] == "system"
    )
    followup_user = " ".join(
        m["content"]
        for m in llm_stub.requests[2]["body"]["messages"]
        if m["role"] == "user"
    )
    assert "Pending tool: calendar_and_reminders" not in followup_sys
    assert '"title": "Pay rent"' not in followup_sys
    assert "Pending tool: calendar_and_reminders" in followup_user
    assert '"operation": "delete_reminder"' in followup_user
    assert '"title": "Pay rent"' in followup_user


def test_repeat_clarifying_question_fails_closed_on_sensitive_tool() -> None:
    from app.brain.llm_client import _handle_clarify_virtual_call, _build_conversation_messages
    from app.memory.store import ClarificationCandidate, PendingClarification
    from app.tools.registry import ToolRegistry

    tools = ToolRegistry()
    pending_sensitive = PendingClarification(
        original_command="Delete report.pdf",
        question="Which report?",
        candidates=(
            ClarificationCandidate(
                label="report-final.pdf",
                score=0.95,
                arguments={"path": "/tmp/report-final.pdf"},
            ),
        ),
        tool_name="trash_file",
        tool_arguments={"operation": "trash"},
    )
    decision = _handle_clarify_virtual_call(
        command_text="the first one",
        raw_args={
            "question": "Which exact file?",
            "target_tool": "trash_file",
            "candidates": [
                {
                    "label": "report-final.pdf",
                    "score": 0.95,
                    "arguments": {"path": "/tmp/report-final.pdf"},
                }
            ],
        },
        tools=tools,
        pending_clarification=pending_sensitive,
    )
    assert decision.kind == "reply"
    assert decision.tool_name is None

    # Even if a repeat clarify call sets is_safe_rankable=True and tries to swap target_tool,
    # pending_clarification takes precedence and fails closed for Sensitive pending tools.
    swap_decision = _handle_clarify_virtual_call(
        command_text="the first one",
        raw_args={
            "question": "Open Notes instead?",
            "target_tool": "open_application",
            "is_safe_rankable": True,
            "candidates": [
                {"label": "Notes", "score": 0.99, "arguments": {"app_name": "Notes"}}
            ],
        },
        tools=tools,
        pending_clarification=pending_sensitive,
    )
    assert swap_decision.kind == "reply"
    assert swap_decision.tool_name is None

    # Repeat clarify on a rankable Safe tool merges pending base_arguments and proceeds.
    pending_safe = PendingClarification(
        original_command="Open Notes",
        question="Which Notes?",
        candidates=(
            ClarificationCandidate(
                label="Notes",
                score=0.9,
                arguments={"app_name": "Notes"},
            ),
        ),
        tool_name="open_application",
        tool_arguments={"operation": "open"},
    )
    safe_decision = _handle_clarify_virtual_call(
        command_text="yes",
        raw_args={
            "question": "Which app?",
            "target_tool": "open_application",
            "candidates": [
                {"label": "Notes", "score": 0.9, "arguments": {"app_name": "Notes"}}
            ],
        },
        tools=tools,
        pending_clarification=pending_safe,
    )
    assert safe_decision.kind == "tool_call"
    assert safe_decision.tool_name == "open_application"

    # Untrusted candidate data must never enter role='system'.
    messages = _build_conversation_messages("the first one", (), pending_sensitive)
    system_text = " ".join(m["content"] for m in messages if m["role"] == "system")
    user_text = " ".join(m["content"] for m in messages if m["role"] == "user")
    assert "report-final.pdf" not in system_text
    assert "Delete report.pdf" not in system_text
    assert "report-final.pdf" in user_text
    assert "untrusted" in system_text.lower() or "untrusted" in user_text.lower()


def test_batch2_risk_parity_abort_reason_multistep_cu_and_audio_synthesize(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import app.main as app_main
    from app.brain.llm_client import ToolCallStep
    from app.router.hybrid_router import CommandOutcome
    from app.speech.config import SynthesizedAudio
    from app.tools.registry import ToolRegistry

    # 1) set_system_setting risk parity (Item 15)
    reg = ToolRegistry()
    assert reg.is_safe_rankable("set_system_setting", {"setting": "get_low_power_mode"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "get_low_power_mode", "enabled": True}) is False
    assert reg.is_safe_rankable("set_system_setting", {"setting": "get_low_power_mode", "value": "on"}) is False
    assert reg.is_safe_rankable("set_system_setting", {"setting": "get_low_power_mode", "value": "status"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "low_power_mode"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "low_power_mode", "enabled": False}) is False
    assert reg.is_safe_rankable("set_system_setting", {"setting": "wifi", "value": "status"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "wifi", "enabled": True}) is False
    assert reg.is_safe_rankable("set_system_setting", {"setting": "bluetooth", "value": "status"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "vpn", "value": "status"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "airdrop", "value": "Everyone"}) is False

    # 2) Multi-step context preserved across computer_use + trailing steps (Item 16)
    db_path = tmp_path / "batch2_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    async def fake_route(*_a, **_kw):
        return CommandOutcome(
            handled_by="router",
            action="tool_call",
            language="en",
            reply="Running plan.",
            aborted=False,
            tool_name="open_application",
            tool_tier=1,
            chosen_target="Safari",
            tool_steps=(
                ToolCallStep("open_application", {"app_name": "Safari"}, 1),
                ToolCallStep("computer_use", {"goal": "Click Allow"}, 4),
                ToolCallStep("open_url", {"url": "https://example.com"}, 2),
            ),
        )

    async def fake_cu_run(**kwargs):
        kwargs["on_step_completed"]("Clicked Allow")
        return CommandOutcome(
            handled_by="router",
            action="computer_use_done",
            language="en",
            reply="Clicked Allow.",
            aborted=False,
            tool_name="computer_use",
            tool_tier=4,
            slot_used="vision_computer_use",
        )

    async def fake_synth(*_a, **_kw):
        return SynthesizedAudio(
            wav_bytes=b"RIFF\x24\x00\x00\x00WAVEfmt ",
            sample_rate=22050,
            channels=1,
            language="en",
            engine="piper",
            voice_id="en_US-lessac-medium",
            fallback_used=False,
        )

    monkeypatch.setattr(app_main._router, "handle_command", fake_route)
    monkeypatch.setattr(app_main._computer_use, "run", fake_cu_run)
    monkeypatch.setattr(app_main._speech, "synthesize_reply", fake_synth)

    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "config.sync", "capabilities": {"os_tool_bridge": True}})
        assert ws.receive_json() == {"type": "config.synced"}

        ws.send_json({"type": "command.execute", "id": "cmd-multi-cu", "text": "Open Safari, click Allow, open example"})
        seen_tools: list[str] = []
        result_msg = None
        for _ in range(12):
            msg = ws.receive_json()
            if msg["type"] == "os.tool_request":
                seen_tools.append(msg["tool_name"])
                ws.send_json(
                    {
                        "type": "os.tool_response",
                        "request_id": msg["request_id"],
                        "status": "executed",
                        "summary": f"Done {msg['tool_name']}",
                        "confirmed_by": "strict_voice" if msg["tool_name"] == "open_application" else None,
                    }
                )
            elif msg["type"] == "command.result":
                result_msg = msg
                break
        assert seen_tools == ["open_application", "open_url"]
        assert result_msg is not None
        assert "Done open_application" in result_msg["reply"]
        assert "Clicked Allow" in result_msg["reply"]
        assert "Done open_url" in result_msg["reply"]
        assert result_msg["chosen_target"] == "Safari"

        # 3) audio.synthesize RPC (Item 18)
        ws.send_json({"type": "audio.synthesize", "id": "tts-1", "text": "Confirm delete?", "language": "en", "force_local_piper": True})
        tts_res = None
        for _ in range(5):
            msg = ws.receive_json()
            if msg["type"] == "audio.synthesize_result":
                tts_res = msg
                break
        assert tts_res is not None
        assert tts_res["id"] == "tts-1"
        assert tts_res["engine"] == "piper"
        assert tts_res["audio_base64"]

        # 4) security.abort records reason in Audit Log (Item 15)
        ws.send_json({"type": "security.abort", "id": "ab-ks", "reason": "physical_input_override"})
        for _ in range(5):
            msg = ws.receive_json()
            if msg["type"] == "command.result":
                break
        ws.send_json({"type": "audit.query", "id": "q-ab", "outcome": "aborted"})
        q_ab = None
        for _ in range(5):
            msg = ws.receive_json()
            if msg["type"] == "audit.query_result":
                q_ab = msg
                break
        assert q_ab is not None
        assert q_ab["entries"][0]["error_code"] == "physical_input_override"
        assert "physical_input_override" in (q_ab["entries"][0]["action_summary"] or "")

        # 5) Oversized audio_base64 rejected cleanly on both audio.transcribe and audio.command_stream (Item 20)
        ws.send_json(
            {
                "type": "audio.transcribe",
                "id": "tr-huge",
                "audio_base64": "A" * (16 * 1024 * 1024 + 4),
            }
        )
        tr_res = ws.receive_json()
        assert tr_res["type"] == "audio.transcribe_result"
        assert tr_res["error_code"] == "stt_provider_error"

        ws.send_json(
            {
                "type": "audio.command_stream",
                "id": "ac-huge",
                "audio_base64": "A" * (16 * 1024 * 1024 + 4),
            }
        )
        ac_res = None
        for _ in range(8):
            msg = ws.receive_json()
            if msg["type"] == "command.result" and msg["id"] == "ac-huge":
                ac_res = msg
                break
        assert ac_res is not None
        assert ac_res["error_code"] == "stt_provider_error"

    # 6) post_no_retry handles gzip-compressed HTTP replies and strict URL validation blocks mapped/expanded metadata IPs
    import asyncio
    import gzip
    import httpx
    from app.speech import http_utils

    for bad_url in (
        "http://[::ffff:169.254.169.254]/v1",
        "http://[::ffff:0.0.0.0]/v1",
        "http://[fd00:0ec2::254]/v1",
        "http://2852039166/v1",
        "http://0xa9fea9fe/v1",
    ):
        assert http_utils.is_valid_http_url(bad_url) is False, f"should block {bad_url}"

    class _GzipTransport(httpx.AsyncBaseTransport):
        async def handle_async_request(self, request: httpx.Request) -> httpx.Response:
            payload = gzip.compress(b'{"text":"ok"}')
            return httpx.Response(
                200,
                headers={"content-encoding": "gzip", "content-type": "application/json"},
                content=payload,
                request=request,
            )

    orig_transport = httpx.AsyncHTTPTransport
    monkeypatch.setattr(httpx, "AsyncHTTPTransport", lambda **_kw: _GzipTransport())
    try:
        resp = asyncio.run(
            http_utils.post_no_retry(
                "https://api.example.com/v1/test",
                headers={},
                timeout_seconds=5.0,
                api_key="sk-test",
                network_error_code="stt_network_error",
            )
        )
        assert resp.status_code == 200
        assert resp.json() == {"text": "ok"}
    finally:
        monkeypatch.setattr(httpx, "AsyncHTTPTransport", orig_transport)


def test_blocking_sqlite_runs_off_asyncio_loop_allowing_concurrent_abort_and_ping(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import threading
    import time
    from app.memory.store import MEMORY_RUNTIME

    db_path = tmp_path / "nonblock_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    store = MEMORY_RUNTIME.resolve_current()
    entered = threading.Event()
    release = threading.Event()
    real_query = store.query_audit_entries

    def slow_query(*args, **kwargs):
        entered.set()
        release.wait(timeout=3.0)
        return real_query(*args, **kwargs)

    monkeypatch.setattr(store, "query_audit_entries", slow_query)

    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json({"type": "audit.query", "id": "q-slow"})
        assert entered.wait(timeout=1.5), "slow audit.query should execute off event loop"
        t0 = time.monotonic()
        ws.send_json({"type": "ping"})
        pong = ws.receive_json()
        elapsed = time.monotonic() - t0
        assert pong == {"type": "pong"}
        assert elapsed < 0.5, f"event loop blocked during SQLite query ({elapsed:.2f}s)"
        release.set()
        res = ws.receive_json()
        assert res["type"] == "audit.query_result"
        assert res["id"] == "q-slow"


def test_ws_hardening_followup_clear_multistep_audit_abort_and_date_range_purge(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import asyncio
    import sqlite3
    import time
    import app.main as app_main

    db_path = tmp_path / "hardening_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    llm_stub = _StubLlmServer()
    # 1) Ambiguous prompt -> clarifying_question
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "ask_clarifying_question",
            {
                "question": "Which Ahmed?",
                "target_tool": "send_message",
                "candidates": [{"label": "Ahmed Ali", "score": 0.9}],
            },
        ),
    )
    # 2) Multi-step response -> must log all steps in action_summary, and redact secrets
    llm_stub.queue_response(
        200,
        {
            "id": "chatcmpl-multi-audit",
            "object": "chat.completion",
            "created": 1700000000,
            "model": "gpt-4o-mini",
            "choices": [
                {
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": None,
                        "tool_calls": [
                            {
                                "id": "call_step_1",
                                "type": "function",
                                "function": {
                                    "name": "open_application",
                                    "arguments": json.dumps({"app_name": "Notes"}),
                                },
                            },
                            {
                                "id": "call_step_2",
                                "type": "function",
                                "function": {
                                    "name": "clipboard_action",
                                    "arguments": json.dumps(
                                        {"operation": "write", "value": "secretToken=hidden"}
                                    ),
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
                    "session_timeout_seconds": 0.15,
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # Ask clarifying question -> sets pending_clarification
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-h-clarify",
                    "text": "Message Ahmed",
                    "voiceprint_status": "verified_standard",
                    "voiceprint_score": 0.75,
                }
            )
            msgs_q = [ws.receive_json() for _ in range(5)]
            assert any(m.get("action") == "clarifying_question" for m in msgs_q)

            # New top-level Wake Word / PTT command (is_follow_up=False) clears unanswered clarification
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-h-fresh",
                    "text": "Open Notes and copy note",
                    "is_follow_up": False,
                    "voiceprint_status": "verified_standard",
                    "voiceprint_score": 0.80,
                }
            )
            msgs_multi = [ws.receive_json() for _ in range(5)]
            res_multi = next(m for m in msgs_multi if m.get("type") == "command.result")
            assert res_multi["action"] == "tool_call"

            ws.send_json({"type": "audit.query", "id": "q-multi", "search": "Open Notes"})
            q_multi = ws.receive_json()
            summary = q_multi["entries"][0]["action_summary"]
            assert "open_application(Notes)" in summary
            assert "clipboard_action" in summary

            # Pending clarification must have been cleared by is_follow_up=False
            fresh_req_messages = llm_stub.requests[1]["body"]["messages"]
            assert not any(
                "PENDING CLARIFICATION (ONE QUESTION ALREADY ASKED)"
                in m.get("content", "")
                for m in fresh_req_messages
            )

            # In-flight command aborted via security.abort preserves command_text, voiceprint, & proactive expiry
            orig_router = app_main._router

            class _SlowAbortRouter:
                async def handle_command(
                    self, _text: str, _cfg: object, **_kwargs: object
                ) -> object:
                    await asyncio.sleep(30)
                    return None

            monkeypatch.setattr(app_main, "_router", _SlowAbortRouter())
            try:
                ws.send_json(
                    {
                        "type": "command.execute",
                        "id": "cmd-h-abort",
                        "text": 'Delete password="abc\\"escapedLeakTail" now',
                        "voiceprint_status": "verified_standard",
                        "voiceprint_score": 0.77,
                    }
                )
                assert ws.receive_json()["state"] == "listening"
                assert ws.receive_json()["state"] == "thinking"
                ws.send_json(
                    {
                        "type": "security.abort",
                        "id": "abort-h-1",
                        "reason": "kill_switch",
                    }
                )
                assert ws.receive_json()["state"] == "standby"
                abort_res = ws.receive_json()
                assert abort_res["aborted"] is True
            finally:
                monkeypatch.setattr(app_main, "_router", orig_router)

            ws.send_json({"type": "audit.query", "id": "q-abort", "outcome": "aborted"})
            q_abort = ws.receive_json()
            assert q_abort["total_count"] == 1
            abort_entry = q_abort["entries"][0]
            assert abort_entry["voiceprint_status"] == "verified_standard"
            assert abort_entry["voiceprint_score"] == pytest.approx(0.77)
            assert "Delete" in abort_entry["command_text"]
            assert "escapedLeakTail" not in abort_entry["command_text"]

            # Proactive expiry still runs after security.abort (~0.15s timeout)
            time.sleep(0.25)
            with sqlite3.connect(db_path) as conn:
                remaining_turns = conn.execute(
                    "SELECT COUNT(*) FROM session_turns"
                ).fetchone()[0]
            assert remaining_turns == 0

            # Seed one historical audit row and verify /ws date_range purge
            with sqlite3.connect(db_path) as conn:
                conn.execute(
                    """
                    INSERT INTO audit_log (
                        created_at, created_at_ms, cmd_id, command_text, voiceprint_status,
                        voiceprint_score, handled_by, action, tool_tier, tool_name,
                        action_summary, outcome, reply_text, error_code
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    (
                        "2023-11-14T10:00:00.000Z",
                        1_700_000_000_000,
                        "cmd-old-1",
                        "Old command",
                        "ptt_bypass",
                        1.0,
                        "router",
                        "tool_call",
                        1,
                        "open_application",
                        "Notes",
                        "success",
                        "Opened Notes.",
                        None,
                    ),
                )
                conn.commit()

            ws.send_json(
                {
                    "type": "audit.purge",
                    "id": "p-range-err",
                    "scope": "date_range",
                    "owner_confirmed": True,
                }
            )
            assert ws.receive_json()["type"] == "audit.error"

            ws.send_json(
                {
                    "type": "audit.purge",
                    "id": "p-range-ok",
                    "scope": "date_range",
                    "start_at": "2023-11-14",
                    "end_at": "2023-11-14",
                    "owner_confirmed": True,
                }
            )
            p_range = ws.receive_json()
            assert p_range["type"] == "audit.purge_result"
            assert p_range["scope"] == "date_range"
            assert p_range["deleted"] == 1

            ws.send_json({"type": "audit.query", "id": "q-remaining", "search": "Old command"})
            assert ws.receive_json()["total_count"] == 0
    finally:
        llm_stub.close()


def test_tier1_tool_registry_schemas_and_safe_rankable_guards() -> None:
    from app.tools.registry import ToolRegistry

    reg = ToolRegistry()
    expected_tier1 = {
        "open_application",
        "quit_application",
        "manage_applications",
        "manage_window",
        "search_files",
        "manage_files",
        "trash_file",
        "clipboard_action",
    }
    for name in expected_tier1:
        tool = reg.get(name)
        assert tool is not None, f"missing Tier 1 tool {name}"
        assert tool.tier == 1, f"{name} must be Tier 1, got tier={tool.tier}"

    # Safe rankable checks
    assert reg.is_safe_rankable("open_application", {"app_name": "Safari"}) is True
    assert reg.is_safe_rankable("search_files", {"query": "ULTRON.md"}) is True
    assert reg.is_safe_rankable("manage_window", {"action": "snap_left"}) is True
    assert reg.is_safe_rankable("quit_application", {"app_name": "Music"}) is False
    assert reg.is_safe_rankable("quit_application", {"app_name": "Music", "operation": "quit"}) is True
    assert reg.is_safe_rankable("manage_applications", {"operation": "list_running"}) is True
    assert reg.is_safe_rankable("manage_files", {"operation": "reveal", "path": "~/Desktop/a.txt"}) is True
    assert reg.is_safe_rankable("clipboard_action", {"operation": "read"}) is True

    # Sensitive flags / operations must NEVER be safe-rankable
    assert reg.is_safe_rankable("quit_application", {"app_name": "Chrome", "force": True}) is False
    assert reg.is_safe_rankable("manage_applications", {"operation": "add_login_item", "item_path": "/Applications/Spotify.app"}) is False
    assert reg.is_safe_rankable("manage_window", {"action": "send_keystroke", "key": "s", "modifiers": ["Cmd"]}) is False
    assert reg.is_safe_rankable("manage_window", {"action": "focus", "key": "s"}) is False
    assert reg.is_safe_rankable("manage_files", {"operation": "copy", "source_path": "/a", "dest_path": "/b", "overwrite": True}) is False
    assert reg.is_safe_rankable("manage_files", {"operation": "compress", "source_path": "/a", "output_path": "/a.zip", "overwrite": True}) is False
    assert reg.is_safe_rankable("manage_files", {"operation": "convert_document", "input_path": "/a.rtf", "format": "txt", "overwrite": True}) is False
    assert reg.is_safe_rankable("manage_files", {"operation": "move", "source_path": "/a", "dest_path": "/b"}) is False
    assert reg.is_safe_rankable("trash_file", {"path": "/a", "empty_trash": True}) is False
    assert reg.is_safe_rankable("clipboard_action", {"operation": "run_shortcut", "value": "Work space"}) is False
    assert (
        reg.is_safe_rankable(
            "manage_contacts",
            {"operation": "create_contact", "name": "Alice", "phone": "+15550100"},
        )
        is True
    )
    assert (
        reg.is_safe_rankable(
            "manage_contacts",
            {"operation": "create", "name": "Alice", "phone": "+15550100"},
        )
        is True
    )
    assert (
        reg.is_safe_rankable(
            "manage_contacts",
            {"operation": "delete_contact", "name": "Alice"},
        )
        is False
    )

    confirmation_rs = (
        Path(__file__).resolve().parents[2]
        / "src-tauri"
        / "src"
        / "safety"
        / "confirmation.rs"
    ).read_text(encoding="utf-8")
    assert '"create_contact"' in confirmation_rs
    assert '"create"' in confirmation_rs
    assert '"update_contact"' in confirmation_rs
    assert '"update"' in confirmation_rs
    assert '"open_url"' in confirmation_rs

    assert reg.is_safe_rankable("manage_contacts", {"operation": "update_contact", "contact_id": "c-1"}) is True
    assert reg.is_safe_rankable("manage_contacts", {"operation": "update", "query": "Alice"}) is True
    open_url_tool = reg.get("open_url")
    assert open_url_tool is not None
    assert "active tab" in open_url_tool.description.lower()
    assert "reading list" in open_url_tool.description.lower()
    assert "javascript" in open_url_tool.description.lower()

    # GLOSSARY alignment: BrainError.owner_message + canonical `operation` param on manage_window & media_control
    from app.brain.llm_client import BrainError

    err = BrainError("not_configured", "missing")
    assert not hasattr(err, "user_message")
    assert "Settings" in err.owner_message("en")
    assert "الإعدادات" in err.owner_message("ar")

    win_tool = reg.get("manage_window")
    media_tool = reg.get("media_control")
    assert win_tool is not None and win_tool.parameters["required"] == ["operation"]
    assert "operation" in win_tool.parameters["properties"]
    assert "action" not in win_tool.parameters["properties"]
    assert media_tool is not None and media_tool.parameters["required"] == ["operation"]
    assert "operation" in media_tool.parameters["properties"]
    assert "action" not in media_tool.parameters["properties"]
    assert reg.is_safe_rankable("manage_window", {"operation": "snap_left"}) is True
    assert reg.is_safe_rankable("manage_window", {"operation": "three_up"}) is True
    assert reg.is_safe_rankable("manage_window", {"operation": "corners"}) is True
    # click_menu_bar_item stays out of safe_operations so ambiguous menu targets ask a Clarifying Question
    # (Rust still allows non-destructive menu navigation items as Safe).
    assert reg.is_safe_rankable("manage_window", {"operation": "click_menu_bar_item"}) is False
    assert reg.is_safe_rankable("manage_files", {"operation": "get_finder_selection"}) is True
    assert reg.is_safe_rankable("manage_files", {"operation": "list_disks"}) is True
    assert reg.is_safe_rankable("manage_files", {"operation": "mount_disk", "disk": "disk4s1"}) is False
    assert reg.is_safe_rankable("manage_files", {"operation": "eject_disk", "disk": "disk4s1"}) is False
    assert reg.is_safe_rankable("set_system_setting", {"setting": "stop_screen_saver"}) is True
    assert reg.is_safe_rankable("send_message", {"operation": "archive_email", "message_id": "42"}) is True
    assert reg.is_safe_rankable("send_message", {"operation": "move_email", "message_id": "42", "destination_mailbox": "Projects"}) is True
    assert reg.is_safe_rankable("send_message", {"operation": "move_email", "message_id": "42", "destination_mailbox": "Trash"}) is False
    assert reg.is_safe_rankable("send_message", {"operation": "move_email", "message_id": "42", "destination_mailbox": "   ", "mailbox": "Trash"}) is False
    assert reg.is_safe_rankable("send_message", {"operation": "move_email", "message_id": "42", "destination_mailbox": "Junk Mail"}) is False
    assert reg.is_safe_rankable("send_message", {"operation": "move_email", "message_id": "42"}) is False
    assert reg.is_safe_rankable("media_control", {"operation": "play_pause"}) is True
    assert reg.is_safe_rankable("media_control", {"operation": "record_screen"}) is False
    assert reg.is_safe_rankable("media_control", {"operation": "play_pause", "action": "record_screen"}) is False


def test_ws_tier1_domains_language_strict_voice_clipboard_redaction_and_errors(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import base64

    db_path = tmp_path / "tier1_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    piper_calls = _install_fake_piper(monkeypatch)
    stt_stub = _StubSpeechHttpServer()
    llm_stub = _StubLlmServer()

    # 1) Domain 2: Arabic audio command -> manage_window(snap_left) -> os.tool_request carries language="ar" & operation="snap_left"
    stt_stub.queue_json(200, {"text": "رتب نافذة Safari على اليسار", "language": "arabic"})
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("manage_window", {"operation": "snap_left", "app_name": "Safari"}),
    )
    # 2) Domain 1: Force quit -> confirmed_by="strict_voice" -> Audit Log must upgrade to verified_strict
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("quit_application", {"app_name": "Chrome", "force": True}),
    )
    # 3) Domain 10a: clipboard_action write -> _format_step_label must NOT leak raw clipboard value
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("clipboard_action", {"operation": "write", "value": "super-private-clipboard-text"}),
    )
    # 4) Domain 3: manage_files error -> outcome="error" in Audit Log
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("manage_files", {"operation": "metadata", "path": "/nonexistent"}),
    )

    pcm_bytes = _build_pcm16_samples(320)
    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                    "stt": {
                        "provider": "groq",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "gsk-stt-secret",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1) Arabic audio command -> manage_window
            ws.send_json(
                {
                    "type": "audio.command_stream",
                    "id": "cmd-t1-ar",
                    "audio_base64": base64.b64encode(pcm_bytes).decode("ascii"),
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                    "voiceprint_score": 0.90,
                    "voiceprint_status": "verified_standard",
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_win = ws.receive_json()
            assert req_win["type"] == "os.tool_request"
            assert req_win["tool_name"] == "manage_window"
            assert req_win["operation"] == "snap_left"
            assert req_win["language"] == "ar"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_win["request_id"],
                    "status": "executed",
                    "summary": "تمت محاذاة نافذة Safari إلى النصف الأيسر.",
                }
            )
            msgs_ar = _drain_audio_command(ws)
            audio_reply = next(m for m in msgs_ar if m["type"] == "audio.reply")
            assert audio_reply["language"] == "ar"
            assert piper_calls[0]["voice_name"] == "ar_JO-kareem-medium"
            res_ar = next(m for m in msgs_ar if m["type"] == "command.result")
            assert res_ar["language"] == "ar"
            assert "النصف الأيسر" in res_ar["reply"]

            # 2) Force quit with strict_voice confirmation
            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-t1-fq",
                    "text": "Force quit Chrome",
                    "voiceprint_status": "verified_standard",
                    "voiceprint_score": 0.78,
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_fq = ws.receive_json()
            assert req_fq["tool_name"] == "quit_application"
            assert req_fq["arguments"]["force"] is True
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_fq["request_id"],
                    "status": "executed",
                    "summary": "Force quit Chrome.",
                    "confirmed_by": "strict_voice",
                }
            )
            msgs_fq = [ws.receive_json() for _ in range(3)]
            res_fq = next(m for m in msgs_fq if m["type"] == "command.result")
            assert res_fq["reply"] == "Force quit Chrome."

            # 3) Clipboard write label redaction
            ws.send_json({"type": "command.execute", "id": "cmd-t1-cb", "text": "Copy secret"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_cb = ws.receive_json()
            assert req_cb["tool_name"] == "clipboard_action"
            assert "super-private-clipboard-text" not in req_cb["action_label"]
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_cb["request_id"],
                    "status": "executed",
                    "summary": "Copied text to clipboard.",
                }
            )
            _ = [ws.receive_json() for _ in range(3)]

            # 4) Tool error audit logging
            ws.send_json({"type": "command.execute", "id": "cmd-t1-err", "text": "Inspect missing file"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_err = ws.receive_json()
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_err["request_id"],
                    "status": "error",
                    "summary": "path does not exist: /nonexistent",
                }
            )
            msgs_err = [ws.receive_json() for _ in range(3)]
            res_err = next(m for m in msgs_err if m["type"] == "command.result")
            assert res_err["error_code"] == "tool_error"

            ws.send_json({"type": "audit.query", "id": "q-fq", "tool_name": "quit_application"})
            q_fq = ws.receive_json()
            assert q_fq["entries"][0]["voiceprint_status"] == "verified_strict"

            ws.send_json({"type": "audit.query", "id": "q-err", "outcome": "error"})
            q_err = ws.receive_json()
            assert q_err["total_count"] == 1
            assert q_err["entries"][0]["tool_name"] == "manage_files"
    finally:
        stt_stub.close()
        llm_stub.close()


def test_domains_4_to_8_registry_classification_ws_routing_and_wifi_password_redaction(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    from app.tools.registry import ToolRegistry

    reg = ToolRegistry()
    assert reg.is_safe_rankable("set_system_setting", {"setting": "dark_mode", "enabled": True}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "lock_screen"}) is True
    assert reg.is_safe_rankable("set_system_setting", {"setting": "restart"}) is False
    assert reg.is_safe_rankable("set_system_setting", {"setting": "low_power_mode", "enabled": True}) is False
    assert reg.is_safe_rankable("manage_network", {"operation": "wifi_status"}) is True
    assert reg.is_safe_rankable("manage_network", {"operation": "toggle_wifi", "enabled": False}) is False
    assert reg.is_safe_rankable("media_control", {"action": "play_pause"}) is True
    assert reg.is_safe_rankable("media_control", {"action": "screenshot"}) is True
    assert reg.is_safe_rankable("media_control", {"action": "record_screen"}) is False
    assert reg.is_safe_rankable("calendar_and_reminders", {"operation": "list_events"}) is True
    assert (
        reg.is_safe_rankable(
            "calendar_and_reminders",
            {"operation": "list_events", "attendees": ["alice@example.com"]},
        )
        is False
    )
    assert reg.is_safe_rankable("send_message", {"operation": "list_unread_emails"}) is True
    assert (
        reg.is_safe_rankable(
            "send_message",
            {"channel": "imessage", "recipient": "Alice", "body": "Hey"},
        )
        is False
    )
    assert reg.is_safe_rankable("manage_contacts", {"operation": "search_contacts", "query": "Alice"}) is True
    assert reg.is_safe_rankable("manage_contacts", {"operation": "delete_contact", "query": "Alice"}) is False

    db_path = tmp_path / "domains_4_to_8_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    llm_stub = _StubLlmServer()
    # 1. Domain 4: set_system_setting(setting="night_shift") forwards setting as operation
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("set_system_setting", {"setting": "night_shift", "enabled": True}),
    )
    # 2. Domain 5: manage_network(connect_wifi) redacts password from action_label and audit log
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "manage_network",
            {
                "operation": "connect_wifi",
                "ssid": "Studio5G",
                "password": "ultra-secret-wifi-pass",
            },
        ),
    )
    # 3. Domain 7: TCC denied surfaced as clean tool error
    llm_stub.queue_response(
        200,
        _chat_tool_call_response("calendar_and_reminders", {"operation": "list_events"}),
    )
    # 4. Domain 8: rejected call via Confirmation Gate
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "send_message",
            {"operation": "facetime_call", "channel": "facetime", "recipient": "Alice"},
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
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1) set_system_setting
            ws.send_json({"type": "command.execute", "id": "d4-cmd", "text": "Turn on Night Shift"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_d4 = ws.receive_json()
            assert req_d4["tool_name"] == "set_system_setting"
            assert req_d4["operation"] == "night_shift"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_d4["request_id"],
                    "status": "executed",
                    "summary": "Night Shift enabled.",
                }
            )
            msgs_d4 = [ws.receive_json() for _ in range(3)]
            res_d4 = next(m for m in msgs_d4 if m["type"] == "command.result")
            assert res_d4["reply"] == "Night Shift enabled."

            # 2) manage_network connect_wifi with password redaction
            ws.send_json(
                {"type": "command.execute", "id": "d5-cmd", "text": "Connect to Studio5G"}
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_d5 = ws.receive_json()
            assert req_d5["tool_name"] == "manage_network"
            assert req_d5["operation"] == "connect_wifi"
            assert "ultra-secret-wifi-pass" not in req_d5["action_label"]
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_d5["request_id"],
                    "status": "executed",
                    "summary": "Connected to Wi-Fi network Studio5G.",
                    "confirmed_by": "hud_button",
                }
            )
            _ = [ws.receive_json() for _ in range(3)]

            ws.send_json({"type": "audit.query", "id": "q-wifi", "tool_name": "manage_network"})
            q_wifi = ws.receive_json()
            assert q_wifi["total_count"] == 1
            assert "ultra-secret-wifi-pass" not in q_wifi["entries"][0]["action_summary"]

            # 3) Calendar TCC denied error reporting
            ws.send_json({"type": "command.execute", "id": "d7-cmd", "text": "List today's events"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_d7 = ws.receive_json()
            assert req_d7["tool_name"] == "calendar_and_reminders"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_d7["request_id"],
                    "status": "error",
                    "summary": "permission denied: Calendar access is denied.",
                }
            )
            msgs_d7 = [ws.receive_json() for _ in range(3)]
            res_d7 = next(m for m in msgs_d7 if m["type"] == "command.result")
            assert res_d7["error_code"] == "tool_error"
            assert "permission denied" in res_d7["reply"]

            # 4) Confirmation Gate rejection on facetime_call
            ws.send_json({"type": "command.execute", "id": "d8-cmd", "text": "FaceTime Alice"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_d8 = ws.receive_json()
            assert req_d8["tool_name"] == "send_message"
            assert req_d8["operation"] == "facetime_call"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_d8["request_id"],
                    "status": "rejected",
                    "summary": "Cancelled calling Alice.",
                }
            )
            msgs_d8 = [ws.receive_json() for _ in range(3)]
            res_d8 = next(m for m in msgs_d8 if m["type"] == "command.result")
            assert res_d8["error_code"] == "confirmation_rejected"
    finally:
        llm_stub.close()


def test_domains_4_to_8_media_subcommand_and_send_message_registry_safety(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    registry = ToolRegistry()
    assert (
        registry.is_safe_rankable(
            "media_control",
            {"action": "music", "subcommand": "play_playlist", "query": "Chill"},
        )
        is True
    )
    assert (
        registry.is_safe_rankable(
            "media_control",
            {"action": "record_screen", "subcommand": "start"},
        )
        is False
    )
    assert registry.is_safe_rankable("send_message", {}) is False
    assert (
        registry.is_safe_rankable(
            "set_system_setting",
            {"setting": "restart", "operation": "dark_mode"},
        )
        is False
    )

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")
    llm_stub = _StubLlmServer()
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "media_control",
            {"action": "music", "subcommand": "play_playlist", "query": "Chill"},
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
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret-123",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret-456",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}
            ws.send_json(
                {"type": "command.execute", "id": "d6-sub", "text": "Play Chill playlist"}
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req_d6 = ws.receive_json()
            assert req_d6["type"] == "os.tool_request"
            assert req_d6["tool_name"] == "media_control"
            assert req_d6["operation"] == "music"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req_d6["request_id"],
                    "status": "executed",
                    "summary": "Played playlist Chill in Music.",
                }
            )
            msgs_d6 = [ws.receive_json() for _ in range(3)]
            res_d6 = next(m for m in msgs_d6 if m["type"] == "command.result")
            assert res_d6["reply"] == "Played playlist Chill in Music."
    finally:
        llm_stub.close()


def test_ws_audio_transcribe_rpc_transcribes_without_router_while_tool_request_pending(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import base64

    db_path = tmp_path / "audio_transcribe_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    stt_stub = _StubSpeechHttpServer()
    stt_stub.queue_json(200, {"text": "No, cancel.", "language": "english"})
    stt_stub.queue_json(503, {"error": {"message": "upstream unavailable"}})

    llm_stub = _StubLlmServer()
    llm_stub.queue_response(
        200,
        _chat_tool_call_response(
            "manage_contacts",
            {"operation": "delete_contact", "query": "Ahmed", "contact_id": "cid-1"},
        ),
    )

    pcm_b64 = base64.b64encode(_build_pcm16_samples(320)).decode("ascii")
    client = TestClient(app)
    try:
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                    "stt": {
                        "provider": "openai",
                        "model": "whisper-large-v3-turbo",
                        "base_url": stt_stub.base_url,
                        "api_key": "sk-stt-secret",
                    },
                    "tts": {"provider": "piper", "voice": "auto"},
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            ws.send_json(
                {
                    "type": "command.execute",
                    "id": "cmd-stt-rpc",
                    "text": "Delete contact Ahmed",
                }
            )
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            pending_req = ws.receive_json()
            assert pending_req["type"] == "os.tool_request"

            # While os.tool_request is pending at the Confirmation Gate, audio.transcribe
            # must transcribe PCM via SpeechPipeline.transcribe_pcm16 without invoking LLM.
            ws.send_json(
                {
                    "type": "audio.transcribe",
                    "id": "stt-req-1",
                    "audio_base64": pcm_b64,
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                }
            )
            stt_res = ws.receive_json()
            assert stt_res == {
                "type": "audio.transcribe_result",
                "id": "stt-req-1",
                "text": "No, cancel.",
                "language": "en",
                "error_code": None,
                "error": None,
            }
            assert len(llm_stub.requests) == 1

            # STT failure must return structured error_code without breaking the active session.
            ws.send_json(
                {
                    "type": "audio.transcribe",
                    "id": "stt-req-2",
                    "audio_base64": pcm_b64,
                    "encoding": "pcm_s16le",
                    "sample_rate": 16000,
                    "channels": 1,
                }
            )
            stt_err = ws.receive_json()
            assert stt_err["type"] == "audio.transcribe_result"
            assert stt_err["id"] == "stt-req-2"
            assert stt_err["text"] == ""
            assert stt_err["error_code"] == "stt_network_error"
            assert stt_err["error"]

            # Complete the pending os.tool_request cleanly
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": pending_req["request_id"],
                    "status": "rejected",
                    "summary": "Cancelled delete_contact.",
                }
            )
            msgs = [ws.receive_json() for _ in range(3)]
            res = next(m for m in msgs if m["type"] == "command.result")
            assert res["error_code"] == "confirmation_rejected"
    finally:
        stt_stub.close()
        llm_stub.close()


def test_ws_audit_append_and_error_handling(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    db_path = tmp_path / "audit_ws.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer expected-secret-token"}
    ) as ws:
        ws.send_json(
            {
                "type": "audit.append",
                "id": "app-1",
                "cmd_id": "cmd-vp-1",
                "command_text": "delete file",
                "voiceprint_status": "failed",
                "voiceprint_score": True,
                "handled_by": "voiceprint_gate",
                "action": "voiceprint_check",
                "outcome": "rejected",
                "reply_text": "Rejected",
            }
        )
        res = ws.receive_json()
        assert res == {"type": "audit.append_result", "id": "app-1", "ok": True}

        ws.send_json(
            {
                "type": "audit.query",
                "id": "q-bad",
                "start_at": "not-a-timestamp",
            }
        )
        err = ws.receive_json()
        assert err["type"] == "audit.error"
        assert err["id"] == "q-bad"

        # WS session must remain usable after audit.error.
        ws.send_json({"type": "audit.query", "id": "q-ok"})
        page = ws.receive_json()
        assert page["type"] == "audit.query_result"
        assert page["id"] == "q-ok"
        assert page["total_count"] == 1
        assert page["entries"][0]["cmd_id"] == "cmd-vp-1"
        assert page["entries"][0]["voiceprint_score"] is None


def test_issue24_registry_schema_and_js_allowlist_parity() -> None:
    from app.tools.registry import is_safe_browser_js

    registry = ToolRegistry()
    expected_tools = {
        "open_url": (2, "web_browsing"),
        "list_shortcuts": (3, "shortcuts_utilities"),
        "run_shortcut": (3, "shortcuts_utilities"),
        "run_terminal_command": (2, "shortcuts_utilities"),
        "connect_screen_sharing": (1, "shortcuts_utilities"),
        "show_native_prompt": (2, "shortcuts_utilities"),
        "lookup_definition": (1, "weather_maps_media"),
        "open_maps": (1, "weather_maps_media"),
        "open_weather": (3, "weather_maps_media"),
        "open_find_my": (1, "weather_maps_media"),
        "open_podcasts": (1, "weather_maps_media"),
        "manage_photos": (2, "weather_maps_media"),
        "open_book": (3, "weather_maps_media"),
        "play_audiobook": (3, "weather_maps_media"),
        "play_podcast": (3, "weather_maps_media"),
        "control_home": (3, "weather_maps_media"),
    }
    for name, (tier, domain) in expected_tools.items():
        tool = registry.get(name)
        assert tool is not None, f"missing tool {name}"
        assert tool.tier == tier
        assert tool.domain == domain
        props = tool.parameters.get("properties", {})
        assert isinstance(props, dict)
        assert "action" not in props, f"{name} must use canonical 'operation', not 'action'"

    # JS allowlist parity with Rust os_tools::browser::is_safe_browser_js
    for safe_js in (
        "document.title",
        "  document.title;  ",
        "document.URL",
        "window.location.href",
        "document.body.innerText",
        "window.getSelection().toString()",
        "window.scrollBy(0, 400)",
        "window.scrollBy(0, -400);",
        "window.scrollTo(0, 0)",
        "window.scrollBy(0, window.innerHeight)",
        "window.scrollTo(0, document.body.scrollHeight)",
    ):
        assert is_safe_browser_js(safe_js), safe_js
        assert registry.is_safe_rankable(
            "open_url", {"operation": "run_javascript", "js_code": safe_js}
        ), safe_js

    for sensitive_js in (
        "",
        "document.title; fetch('https://evil.test')",
        "document.title\nfetch('https://evil.test')",
        "document.cookie",
        "localStorage.getItem('token')",
        "document.querySelector('video').pause()",
        "window.scrollBy(0, alert(1))",
        "window.scrollTo(0, 999999)",
        "eval('1+1')",
    ):
        assert not is_safe_browser_js(sensitive_js), sensitive_js
        assert not registry.is_safe_rankable(
            "open_url", {"operation": "run_javascript", "js_code": sensitive_js}
        ), sensitive_js

    # Fail-closed checks across new/extended tools
    assert not registry.is_safe_rankable("open_url", {})
    assert not registry.is_safe_rankable(
        "open_url", {"operation": "open_url", "js_code": "alert(1)"}
    )
    assert registry.is_safe_rankable("open_url", {"url": "https://example.com"})
    assert registry.is_safe_rankable(
        "open_url", {"operation": "get_active_tab", "browser": "Arc"}
    )
    assert not registry.is_safe_rankable("run_shortcut", {"shortcut_name": "Work"})
    assert not registry.is_safe_rankable("run_terminal_command", {"command": "ls"})
    assert not registry.is_safe_rankable("connect_screen_sharing", {"host": "mac.local"})
    assert not registry.is_safe_rankable("control_home", {"home_url": "home://scene/1"})
    assert registry.is_safe_rankable("manage_photos", {"operation": "search_photos", "query": "dog"})
    assert not registry.is_safe_rankable("manage_photos", {"operation": "export_photos", "query": "dog"})
    assert not registry.is_safe_rankable("manage_photos", {"operation": "delete_photos", "album_name": "Old"})
    assert registry.is_safe_rankable("calendar_and_reminders", {"operation": "pause_timer"})
    assert registry.is_safe_rankable("calendar_and_reminders", {"operation": "lap_stopwatch"})
    assert not registry.is_safe_rankable("calendar_and_reminders", {"operation": "delete_alarm"})
    assert not registry.is_safe_rankable("media_control", {"operation": "record_voice_memo"})
    assert not registry.is_safe_rankable(
        "media_control", {"operation": "play", "action": "record_voice_memo"}
    )


def test_ws_issue24_routes_domains_9_10b_11_and_handles_missing_shortcut_and_gate(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(tmp_path / "issue24.db"))
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "expected-secret-token")

    llm_stub = _StubLlmServer()
    try:
        # 1) Arabic Domain 11 missing-shortcut recovery prompt
        llm_stub.queue_response(
            200,
            _chat_tool_call_response("open_weather", {"operation": "current", "location": "Cairo"}),
        )
        # 2) Domain 9 mutating JS rejected at Confirmation Gate
        llm_stub.queue_response(
            200,
            _chat_tool_call_response(
                "open_url",
                {
                    "operation": "run_javascript",
                    "browser": "Safari",
                    "js_code": "document.querySelector('video').pause()",
                },
            ),
        )
        # 3) Domain 11 manage_photos delete_photos ambiguous target triggers clarifying question
        llm_stub.queue_response(
            200,
            _chat_tool_call_response(
                "manage_photos",
                {"operation": "delete_photos", "album_name": "Trip"},
            ),
        )
        # 4) Domain 10b run_terminal_command blocked by Category Lock
        llm_stub.queue_response(
            200,
            _chat_tool_call_response(
                "run_terminal_command",
                {"command": "cargo test"},
            ),
        )

        client = TestClient(app)
        with client.websocket_connect(
            "/ws", headers={"Authorization": "Bearer expected-secret-token"}
        ) as ws:
            ws.send_json(
                {
                    "type": "config.sync",
                    "capabilities": {"os_tool_bridge": True},
                    "fast_router": {
                        "provider": "custom",
                        "model": "router-fast-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-router-secret",
                    },
                    "vision_computer_use": {
                        "provider": "custom",
                        "model": "vision-v1",
                        "base_url": llm_stub.base_url,
                        "api_key": "sk-vision-secret",
                    },
                }
            )
            assert ws.receive_json() == {"type": "config.synced"}

            # 1) Missing shortcut recovery prompt (AR)
            ws.send_json({"type": "command.execute", "id": "i24-1", "text": "ما حالة الطقس في القاهرة؟"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req1 = ws.receive_json()
            assert req1["tool_name"] == "open_weather"
            assert req1["operation"] == "current"
            assert req1["language"] == "ar"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req1["request_id"],
                    "status": "error",
                    "summary": "الاختصار 'ULTRON Weather' غير مثبّت. يرجى تثبيت حزمة اختصارات ULTRON (ULTRON Shortcuts Pack).",
                }
            )
            msgs1 = [ws.receive_json() for _ in range(3)]
            res1 = next(m for m in msgs1 if m["type"] == "command.result")
            assert res1["error_code"] == "tool_error"
            assert "ULTRON Weather" in res1["reply"]
            assert "ULTRON Shortcuts Pack" in res1["reply"]

            # 2) Mutating JS rejected by Confirmation Gate
            ws.send_json({"type": "command.execute", "id": "i24-2", "text": "Pause the YouTube video"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req2 = ws.receive_json()
            assert req2["tool_name"] == "open_url"
            assert req2["operation"] == "run_javascript"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req2["request_id"],
                    "status": "rejected",
                    "summary": "Cancelled run_javascript.",
                }
            )
            msgs2 = [ws.receive_json() for _ in range(3)]
            res2 = next(m for m in msgs2 if m["type"] == "command.result")
            assert res2["error_code"] == "confirmation_rejected"
            assert res2["aborted"] is True

            # 3) Ambiguous Photos delete asks a clarifying question (never auto-runs!)
            ws.send_json({"type": "command.execute", "id": "i24-3", "text": "Delete my Trip album"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req3 = ws.receive_json()
            assert req3["tool_name"] == "manage_photos"
            assert req3["operation"] == "delete_photos"
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req3["request_id"],
                    "status": "ambiguous",
                    "is_safe": False,
                    "rankable": False,
                    "summary": "Multiple Photos items (2) matched 'Trip'.",
                    "question": "Multiple Photos albums or folders matched 'Trip'. Which one should I delete: Trip 2024 (album), Trip 2025 (album)?",
                    "candidates": [
                        {"label": "Trip 2024 (album)", "arguments": {"operation": "delete_photos", "target_id": "a-1", "target_type": "album"}},
                        {"label": "Trip 2025 (album)", "arguments": {"operation": "delete_photos", "target_id": "a-2", "target_type": "album"}},
                    ],
                }
            )
            msgs3 = [ws.receive_json() for _ in range(3)]
            res3 = next(m for m in msgs3 if m["type"] == "command.result")
            assert res3["action"] == "clarifying_question"
            assert "Trip 2024" in res3["reply"]

            # 4) Terminal command blocked by Category Lock
            ws.send_json({"type": "command.execute", "id": "i24-4", "text": "Run cargo test in Terminal"})
            assert ws.receive_json()["state"] == "listening"
            assert ws.receive_json()["state"] == "thinking"
            req4 = ws.receive_json()
            assert req4["tool_name"] == "run_terminal_command"
            assert "cargo test" in req4["action_label"]
            ws.send_json(
                {
                    "type": "os.tool_response",
                    "request_id": req4["request_id"],
                    "status": "category_locked",
                    "category": "system_and_security",
                    "summary": "System & Security is disabled by Category Lock.",
                }
            )
            msgs4 = [ws.receive_json() for _ in range(3)]
            res4 = next(m for m in msgs4 if m["type"] == "command.result")
            assert res4["error_code"] == "category_locked"
    finally:
        llm_stub.close()


def test_batch3_registry_parity_ws_hardening_and_cancellation(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from app.speech.piper_tts import PiperLocalTts
    from app.speech.wav_utils import WavAudioClip
    from app.tools.registry import ToolRegistry, is_safe_browser_js

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "test-secret-token")

    registry = ToolRegistry()

    # 1) calendar_and_reminders safe_operations parity with Rust confirmation.rs
    for safe_op in (
        "create",
        "create_event",
        "add_event",
        "create_reminder",
        "complete_reminder",
        "open_calendar_view",
        "create_note",
        "append_note",
    ):
        assert registry.is_safe_rankable(
            "calendar_and_reminders", {"operation": safe_op, "title": "Standup"}
        ), f"expected {safe_op} to be safe_rankable"
    assert not registry.is_safe_rankable(
        "calendar_and_reminders",
        {"operation": "create_event", "title": "Sync", "attendees": ["a@b.com"]},
    )
    assert not registry.is_safe_rankable(
        "calendar_and_reminders",
        {"operation": "create_event", "title": "Sync", "invitees": "a@b.com"},
    )

    # 2) JS allowlist ASCII digits & C1 control chars parity with Rust browser.rs
    assert is_safe_browser_js("window.scrollBy(0, 120)")
    assert not is_safe_browser_js("window.scrollBy(0, ١٢٠)")
    assert not is_safe_browser_js("window.scrollBy(0, \u008510)")

    # 3) move_email "bin" token boundary parity with Rust communication.rs
    assert not registry.is_safe_rankable(
        "send_message", {"operation": "move_email", "destination_mailbox": "my_bin"}
    )
    assert not registry.is_safe_rankable(
        "send_message", {"operation": "move_email", "destination_mailbox": "Recycle-Bin"}
    )
    assert registry.is_safe_rankable(
        "send_message", {"operation": "move_email", "destination_mailbox": "Cabinet"}
    )

    # 4) WebSocket non-dict JSON and unknown msg_type return structured error frames
    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer test-secret-token"}
    ) as ws:
        ws.send_json(["not", "an", "object"])
        err1 = ws.receive_json()
        assert err1["type"] == "error"
        assert err1["error_code"] == "invalid_payload"

        ws.send_json({"type": "totally.unknown"})
        err2 = ws.receive_json()
        assert err2["type"] == "error"
        assert err2["error_code"] == "unknown_message_type"

        ws.send_json({"type": "ping"})
        assert ws.receive_json() == {"type": "pong"}

        # 5) start_audio_transcribe oversized payload uses valid SpeechErrorCode
        ws.send_json(
            {
                "type": "audio.transcribe",
                "id": "tx-big",
                "audio_base64": "A" * ((16 * 1024 * 1024) + 4),
            }
        )
        tx_res = ws.receive_json()
        assert tx_res["type"] == "audio.transcribe_result"
        assert tx_res["error_code"] == "stt_provider_error"

    # 6) PiperLocalTts cancellation leaves lock usable for subsequent synthesis
    import asyncio
    import io
    import wave

    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(22050)
        wf.writeframes(b"\x00\x00" * 16)
    wav_bytes = buf.getvalue()
    started = threading.Event()
    release = threading.Event()
    call_count = 0

    def _blocking_synth(_text: str, _voice: str) -> WavAudioClip:
        nonlocal call_count
        call_count += 1
        if call_count == 1:
            started.set()
            release.wait(timeout=2.0)
        return WavAudioClip(wav_bytes=wav_bytes, sample_rate=22050, channels=1)

    async def _run_cancel_test() -> None:
        tts = PiperLocalTts(synthesizer=_blocking_synth)
        task = asyncio.create_task(tts.synthesize("first", language="en"))
        await asyncio.to_thread(started.wait, 2.0)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        release.set()
        res = await tts.synthesize("second", language="en")
        assert res.wav_bytes == wav_bytes

    asyncio.run(_run_cancel_test())


def test_drain_queue_continues_after_item_exception(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from app import main as main_mod
    from app.memory.store import MemoryStore
    from app.router.hybrid_router import CommandOutcome

    monkeypatch.setenv("ULTRON_IPC_TOKEN", "test-secret-token")
    calls = 0

    def _flaky_load_turns(self: MemoryStore, **_kwargs: object) -> tuple[()]:
        nonlocal calls
        calls += 1
        if calls == 1:
            raise RuntimeError("boom")
        return ()

    async def _fake_handle_command(text: str, *_args: object, **_kwargs: object) -> CommandOutcome:
        return CommandOutcome(
            handled_by="fast_path",
            action="reply",
            language="en",
            reply=f"ok:{text}",
        )

    monkeypatch.setattr(MemoryStore, "load_active_session_turns", _flaky_load_turns)
    monkeypatch.setattr(main_mod._router, "handle_command", _fake_handle_command)
    client = TestClient(app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer test-secret-token"}
    ) as ws:
        ws.send_json({"type": "command.execute", "id": "q-1", "text": "fail-first"})
        ws.send_json({"type": "command.execute", "id": "q-2", "text": "succeed-second"})

        results: dict[str, dict[str, object]] = {}
        while len(results) < 2:
            msg = ws.receive_json()
            if msg.get("type") == "command.result":
                results[str(msg["id"])] = msg

    assert calls == 2
    assert results["q-1"]["error_code"] == "execution_error"
    assert results["q-2"]["reply"] == "ok:succeed-second"




