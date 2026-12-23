from __future__ import annotations

import asyncio
import json
from pathlib import Path
from types import SimpleNamespace
from typing import Any

from fastapi.testclient import TestClient

from app.brain.llm_client import RuntimeLlmConfig, RuntimeSlotConfig
from app.computer_use.agent import ComputerUseAgent, normalize_step_limit
import app.main as main_mod
from app.memory.redaction import sanitize_audit_mapping, sanitize_audit_text
from app.memory.store import MemoryStore


def _vision_tool_resp(action: dict[str, object]) -> SimpleNamespace:
    return SimpleNamespace(
        choices=[
            SimpleNamespace(
                message=SimpleNamespace(
                    content=None,
                    tool_calls=[
                        SimpleNamespace(
                            function=SimpleNamespace(
                                name="computer_use_action",
                                arguments=json.dumps(action),
                            )
                        )
                    ],
                )
            )
        ]
    )


def test_computer_use_agent_sends_ax_and_vision_every_step_and_verifies_next_step() -> None:
    vision_calls: list[list[dict[str, Any]]] = []
    os_requests: list[dict[str, object]] = []
    hud_states: list[tuple[str, str]] = []
    recorded_steps: list[str] = []

    planned_actions = [
        {
            "operation": "click",
            "description": "Click Compose button",
            "element_id": "e1",
            "x": 999,
            "y": 999,
        },
        {
            "operation": "click",
            "description": "Click custom canvas icon",
            "x": 420,
            "y": 310,
        },
        {
            "operation": "hotkey",
            "description": "Press Return",
            "key": "return",
            "modifiers": ["cmd"],
        },
        {
            "operation": "done",
            "description": "Finished composing",
            "summary": "Sent the draft after verifying screen.",
        },
    ]

    async def fake_vision(
        slot: RuntimeSlotConfig,
        messages: list[dict[str, Any]],
        tools: list[dict[str, object]],
    ) -> SimpleNamespace:
        assert slot.model == "vision-model"
        assert tools[0]["function"]["name"] == "computer_use_action"  # type: ignore[index]
        vision_calls.append(messages)
        return _vision_tool_resp(planned_actions[len(vision_calls) - 1])

    async def fake_os_tool(req: dict[str, object]) -> dict[str, object]:
        os_requests.append(req)
        op = req["operation"]
        if op == "get_ax_tree":
            return {
                "request_id": req["request_id"],
                "status": "executed",
                "summary": "Captured AX tree (1 element).",
                "data": {
                    "snapshot_id": len(vision_calls) + 1,
                    "focused_element_id": f"e{len(vision_calls) + 1}",
                    "focused_text_input": len(vision_calls) == 2,
                    "elements": [{"element_id": "e1", "role": "AXButton", "label": f"Compose-{len(vision_calls)}"}],
                },
            }
        if op == "capture_screen":
            return {
                "request_id": req["request_id"],
                "status": "executed",
                "summary": "Captured screen (2880x1800 px @ 2.0x).",
                "data": {
                    "png_base64": "SECRET_PNG_BASE64_SHOULD_NOT_LEAK_" + "A" * 80,
                    "mime_type": "image/png",
                    "metadata": {
                        "display_id": 1,
                        "display_origin_x": 0.0,
                        "display_origin_y": 0.0,
                        "logical_width": 1440.0,
                        "logical_height": 900.0,
                        "pixel_width": 2880,
                        "pixel_height": 1800,
                        "backing_scale_factor": 2.0,
                    },
                },
            }
        return {
            "request_id": req["request_id"],
            "status": "executed",
            "summary": f"Executed {op}.",
        }

    async def fake_send_state(state: str, *, transcript: str = "", detail: str = "") -> None:
        hud_states.append((state, detail))

    agent = ComputerUseAgent(vision_call=fake_vision)
    outcome = asyncio.run(
        agent.run(
            cmd_id="cmd-cu-1",
            goal="Compose message",
            app_name="Mail",
            language="en",
            config=RuntimeLlmConfig(
                vision_computer_use=RuntimeSlotConfig(
                    provider="custom",
                    model="vision-model",
                    base_url="http://127.0.0.1:1/v1",
                    api_key="sk-test",
                )
            ),
            step_limit=25,
            request_os_tool=fake_os_tool,
            send_state=fake_send_state,
            on_step_completed=recorded_steps.append,
        )
    )

    assert outcome.action == "computer_use_done"
    assert outcome.tool_tier == 4
    assert outcome.slot_used == "vision_computer_use"
    assert len(vision_calls) == 4
    for idx, msgs in enumerate(vision_calls):
        content = msgs[1]["content"]
        obs = json.loads(content[0]["text"])
        assert "ax_tree" in obs
        assert "untrusted" in msgs[0]["content"].lower()
        assert "untrusted" in str(obs.get("security_note", "")).lower()
        assert content[1]["type"] == "image_url"
        assert content[1]["image_url"]["url"].startswith("data:image/png;base64,")
        if idx > 0:
            assert obs["last_step_outcome"] is not None
            assert obs["prior_action_verification"]["ax_changed"] is True
        assert "step_limit" in obs and "step_budget" not in obs

    # element_id wins over raw (x, y) on first click; fallback uses screenshot_px on second click
    click_reqs = [r for r in os_requests if r["operation"] == "click"]
    assert click_reqs[0]["arguments"]["element_id"] == "e1"  # type: ignore[index]
    assert "x" not in click_reqs[0]["arguments"]  # type: ignore[operator]
    assert click_reqs[1]["arguments"]["coordinate_space"] == "screenshot_px"  # type: ignore[index]
    assert click_reqs[1]["arguments"]["x"] == 420  # type: ignore[index]

    hotkey_reqs = [r for r in os_requests if r["operation"] == "hotkey"]
    assert hotkey_reqs[0]["text_input_focused"] is True
    assert hud_states[0][0] == "acting"

    # Zero screenshot base64 in completed steps or outcome reply
    assert len(recorded_steps) == 3
    assert all("SECRET_PNG_BASE64" not in s for s in recorded_steps)
    assert "SECRET_PNG_BASE64" not in outcome.reply


    assert "[REDACTED]" in str(sanitize_audit_mapping({"png_base64": "AAAA"}))
    assert "[BINARY_OMITTED]" in sanitize_audit_text("A" * 80)


def test_offline_litellm_env_flags_set_without_overwriting(monkeypatch: Any) -> None:
    import os
    from app.brain.llm_client import ensure_litellm_offline_env

    for key in (
        "LITELLM_LOCAL_MODEL_COST_MAP",
        "LITELLM_OFFLINE_MODE",
        "LITELLM_LOCAL_ANTHROPIC_BETA_HEADERS",
    ):
        monkeypatch.delenv(key, raising=False)

    ensure_litellm_offline_env()
    assert os.environ["LITELLM_LOCAL_MODEL_COST_MAP"] == "True"
    assert os.environ["LITELLM_OFFLINE_MODE"] == "true"
    assert os.environ["LITELLM_LOCAL_ANTHROPIC_BETA_HEADERS"] == "True"

    monkeypatch.setenv("LITELLM_OFFLINE_MODE", "custom_value")
    ensure_litellm_offline_env()
    assert os.environ["LITELLM_OFFLINE_MODE"] == "custom_value"


def test_computer_use_step_limit_pauses_resumes_and_stops_cleanly() -> None:
    assert normalize_step_limit(4) == 25
    assert normalize_step_limit(101) == 25
    assert normalize_step_limit(5) == 5

    def _run_with_limit_decision(decision: str) -> tuple[Any, list[dict[str, object]]]:
        step_idx = 0
        limit_prompts: list[dict[str, object]] = []

        async def fake_vision(
            slot: RuntimeSlotConfig,
            messages: list[dict[str, Any]],
            tools: list[dict[str, object]],
        ) -> SimpleNamespace:
            nonlocal step_idx
            step_idx += 1
            if step_idx <= 6:
                return _vision_tool_resp({"operation": "wait", "description": f"Wait {step_idx}", "ms": 1})
            return _vision_tool_resp({"operation": "done", "description": "Done", "summary": "Completed after resume."})

        async def fake_os_tool(req: dict[str, object]) -> dict[str, object]:
            op = req["operation"]
            if op == "confirm_step_limit":
                limit_prompts.append(req)
                return {"request_id": req["request_id"], "status": decision, "summary": decision}
            if op == "get_ax_tree":
                return {"request_id": req["request_id"], "status": "executed", "summary": "ok", "data": {"elements": []}}
            if op == "capture_screen":
                return {
                    "request_id": req["request_id"],
                    "status": "executed",
                    "summary": "ok",
                    "data": {"png_base64": "iVBORw0KGgo=", "mime_type": "image/png", "metadata": {}},
                }
            return {"request_id": req["request_id"], "status": "executed", "summary": "waited"}

        async def fake_send_state(*args: object, **kwargs: object) -> None:
            return None

        outcome = asyncio.run(
            ComputerUseAgent(vision_call=fake_vision).run(
                cmd_id="cmd-limit",
                goal="Long task",
                app_name=None,
                language="en",
                config=RuntimeLlmConfig(
                    vision_computer_use=RuntimeSlotConfig(
                        provider="openai",
                        model="gpt-4o",
                        api_key="sk-test",
                    )
                ),
                step_limit=5,
                request_os_tool=fake_os_tool,
                send_state=fake_send_state,
            )
        )
        return outcome, limit_prompts

    resumed_outcome, resumed_prompts = _run_with_limit_decision("executed")
    assert len(resumed_prompts) == 1
    assert resumed_prompts[0]["arguments"]["steps_completed"] == 5  # type: ignore[index]
    assert resumed_prompts[0]["arguments"]["additional_steps"] == 5  # type: ignore[index]
    assert resumed_outcome.action == "computer_use_done"
    assert resumed_outcome.reply == "Completed after resume."

    stopped_outcome, stopped_prompts = _run_with_limit_decision("rejected")
    assert len(stopped_prompts) == 1
    assert stopped_outcome.action == "computer_use_step_limit_reached"
    assert stopped_outcome.aborted is False
    assert "5 steps" in stopped_outcome.reply
    assert "Step 5" in stopped_outcome.reply


def test_computer_use_surfaces_screen_privacy_3801_recovery_over_ws(
    monkeypatch: Any, tmp_path: Path
) -> None:
    db_path = tmp_path / "memory.db"
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "cu-token")
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))

    class StubRouter:
        def abort_outcome(self, language: str = "en") -> Any:
            raise NotImplementedError

        async def handle_command(self, text: str, *args: object, **kwargs: object) -> Any:
            from app.brain.llm_client import ToolCallStep
            from app.router.hybrid_router import CommandOutcome

            return CommandOutcome(
                handled_by="router",
                action="tool_call",
                language="ar" if "شاشة" in text else "en",
                reply="Starting Computer Use.",
                tool_name="computer_use",
                tool_arguments={"goal": text},
                tool_tier=4,
                slot_used="fast_router",
                tool_steps=(ToolCallStep("computer_use", {"goal": text}, 4),),
            )

    monkeypatch.setattr(main_mod, "_router", StubRouter())

    client = TestClient(main_mod.app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer cu-token"}
    ) as ws:
        ws.send_json(
            {
                "type": "config.sync",
                "fast_router": {"provider": "openai", "model": "gpt-4o-mini", "api_key": "sk-f"},
                "vision_computer_use": {"provider": "openai", "model": "gpt-4o", "api_key": "sk-v"},
                "capabilities": {"os_tool_bridge": True},
                "computer_use_step_limit": 10,
            }
        )
        assert ws.receive_json() == {"type": "config.synced"}
        ws.send_json({"type": "command.execute", "id": "ws-cu-1", "text": "اضبط الشاشة"})

        saw_ax = False
        saw_cap = False
        result_msg = None
        for _ in range(10):
            msg = ws.receive_json()
            if msg.get("type") == "os.tool_request":
                if msg.get("operation") == "get_ax_tree":
                    saw_ax = True
                    ws.send_json(
                        {
                            "type": "os.tool_response",
                            "request_id": msg["request_id"],
                            "status": "executed",
                            "summary": "Captured AX tree (0 elements).",
                            "data": {"elements": []},
                        }
                    )
                elif msg.get("operation") == "capture_screen":
                    saw_cap = True
                    ws.send_json(
                        {
                            "type": "os.tool_response",
                            "request_id": msg["request_id"],
                            "status": "error",
                            "summary": "انتهى إذن تسجيل الشاشة في macOS 15 (-3801).",
                        }
                    )
            elif msg.get("type") == "command.result":
                result_msg = msg
                break

        assert saw_ax and saw_cap
        assert result_msg is not None
        assert "-3801" in result_msg["reply"]
        assert result_msg["error_code"] == "tool_error"
        # Drain trailing standby state update
        _ = ws.receive_json()

    store = MemoryStore(db_path)
    entries = store.query_audit_entries().entries
    assert len(entries) == 1
    assert "-3801" in entries[0].reply_text
    assert "png_base64" not in (entries[0].action_summary or "")


def test_computer_use_step_limit_pause_and_resume_over_ws(
    monkeypatch: Any, tmp_path: Path
) -> None:
    db_path = tmp_path / "memory_limit.db"
    monkeypatch.setenv("ULTRON_IPC_TOKEN", "cu-limit-token")
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))

    class StubRouter:
        def abort_outcome(self, language: str = "en") -> Any:
            raise NotImplementedError

        async def handle_command(self, text: str, *args: object, **kwargs: object) -> Any:
            from app.brain.llm_client import ToolCallStep
            from app.router.hybrid_router import CommandOutcome

            return CommandOutcome(
                handled_by="router",
                action="tool_call",
                language="en",
                reply="Starting Computer Use.",
                tool_name="computer_use",
                tool_arguments={"goal": text},
                tool_tier=4,
                slot_used="fast_router",
                tool_steps=(ToolCallStep("computer_use", {"goal": text}, 4),),
            )

    step_count = 0

    async def fake_vision(
        slot: RuntimeSlotConfig,
        messages: list[dict[str, Any]],
        tools: list[dict[str, object]],
    ) -> SimpleNamespace:
        nonlocal step_count
        step_count += 1
        if step_count <= 6:
            return _vision_tool_resp({"operation": "wait", "description": f"Step {step_count}", "ms": 1})
        return _vision_tool_resp({"operation": "done", "description": "Done", "summary": "Finished via /ws resume."})

    monkeypatch.setattr(main_mod, "_router", StubRouter())
    monkeypatch.setattr(main_mod, "_computer_use", ComputerUseAgent(vision_call=fake_vision))

    client = TestClient(main_mod.app)
    with client.websocket_connect(
        "/ws", headers={"Authorization": "Bearer cu-limit-token"}
    ) as ws:
        ws.send_json(
            {
                "type": "config.sync",
                "fast_router": {"provider": "openai", "model": "gpt-4o-mini", "api_key": "sk-f"},
                "vision_computer_use": {"provider": "openai", "model": "gpt-4o", "api_key": "sk-v"},
                "capabilities": {"os_tool_bridge": True},
                "computer_use_step_limit": 5,
            }
        )
        assert ws.receive_json() == {"type": "config.synced"}
        ws.send_json({"type": "command.execute", "id": "ws-cu-limit", "text": "Run long workflow"})

        limit_seen = False
        result_msg = None
        for _ in range(40):
            msg = ws.receive_json()
            if msg.get("type") == "os.tool_request":
                op = msg.get("operation")
                if op == "confirm_step_limit":
                    limit_seen = True
                    assert msg["arguments"]["steps_completed"] == 5
                    assert msg["arguments"]["additional_steps"] == 5
                    ws.send_json({"type": "os.tool_response", "request_id": msg["request_id"], "status": "executed", "summary": "Approved"})
                elif op == "get_ax_tree":
                    ws.send_json({"type": "os.tool_response", "request_id": msg["request_id"], "status": "executed", "summary": "ok", "data": {"elements": []}})
                elif op == "capture_screen":
                    ws.send_json({"type": "os.tool_response", "request_id": msg["request_id"], "status": "executed", "summary": "ok", "data": {"png_base64": "iVBORw0KGgo=", "mime_type": "image/png", "metadata": {}}})
                else:
                    ws.send_json({"type": "os.tool_response", "request_id": msg["request_id"], "status": "executed", "summary": "waited"})
            elif msg.get("type") == "command.result":
                result_msg = msg
                break

        assert limit_seen
        assert result_msg is not None
        assert result_msg["action"] == "computer_use_done"
        assert result_msg["reply"] == "Finished via /ws resume."
        _ = ws.receive_json()
