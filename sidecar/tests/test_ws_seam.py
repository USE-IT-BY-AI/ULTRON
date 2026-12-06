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




