import json
import os
import subprocess
import sys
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
    assert result["handled_by"] == "unrouted"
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



