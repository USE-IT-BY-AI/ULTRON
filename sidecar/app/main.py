import argparse
import asyncio
from collections import deque
from collections.abc import Callable
from contextlib import suppress
from dataclasses import dataclass, field, replace
import hmac
import json
import math
import os
import socket
import sqlite3
import sys
import threading

from fastapi import FastAPI, WebSocket, WebSocketDisconnect, status
import uvicorn

from app.brain.llm_client import BrainError, RuntimeLlmConfig, ToolCallStep, pick_top_candidate
from app.computer_use.agent import ComputerUseAgent, DEFAULT_STEP_LIMIT, normalize_step_limit
from app.memory.messages import (
    format_chosen_reply_prefix,
    format_chosen_step_summary,
    format_clarifying_question,
    format_stopped_step_reply,
    format_unresolved_clarification_reply,
)
from app.memory.store import (
    DEFAULT_SESSION_TIMEOUT_SECONDS,
    MAX_SESSION_TIMEOUT_SECONDS,
    MEMORY_RUNTIME,
    ClarificationCandidate,
    PendingClarification,
    SessionTurn,
    VoiceprintContext,
    sanitize_audit_mapping,
)
from app.router.hybrid_router import CommandOutcome, HybridRouter
from app.speech.config import RuntimeSpeechConfig, SpeechError, SynthesizedAudio
from app.speech.language import detect_dominant_language
from app.speech.pipeline import SpeechPipeline

app = FastAPI(title="ULTRON Sidecar", version="0.1.0")
_router = HybridRouter()
_speech = SpeechPipeline()
_computer_use = ComputerUseAgent()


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
    return hmac.compare_digest(provided.encode("utf-8"), expected.encode("utf-8"))


_MAX_AUDIO_BASE64_BYTES = 16 * 1024 * 1024


def _is_parent_alive(expected_pid: int) -> bool:
    if os.getppid() != expected_pid:
        return False
    try:
        os.kill(expected_pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def _start_parent_watchdog(server: uvicorn.Server) -> None:
    raw_pid = os.environ.get("ULTRON_PARENT_PID", "").strip()
    if not raw_pid:
        return
    try:
        expected_pid = int(raw_pid)
    except ValueError:
        return
    if expected_pid <= 1:
        return

    def _watch() -> None:
        while not server.should_exit:
            if not _is_parent_alive(expected_pid):
                server.should_exit = True
                return
            threading.Event().wait(1.5)

    threading.Thread(target=_watch, name="ultron-parent-watchdog", daemon=True).start()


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


def _coerce_float(raw: object) -> float | None:
    if isinstance(raw, bool) or raw is None:
        return None
    if isinstance(raw, (int, float)):
        return float(raw)
    if isinstance(raw, str):
        try:
            return float(raw.strip())
        except ValueError:
            return None
    return None


def _parse_positive_timeout(raw: object, default: float) -> float:
    parsed = _coerce_float(raw)
    if parsed is None or parsed <= 0.0 or parsed > MAX_SESSION_TIMEOUT_SECONDS:
        return default
    return parsed


def _opt_str(payload: dict[str, object], key: str) -> str | None:
    val = payload.get(key)
    return str(val) if val is not None else None


def _resolve_voiceprint_context(
    payload: dict[str, object], *, default_status: str
) -> VoiceprintContext:
    score = _coerce_float(payload.get("voiceprint_score"))
    raw_status = payload.get("voiceprint_status")
    if isinstance(raw_status, str) and raw_status.strip():
        return VoiceprintContext(status=raw_status.strip(), score=score)
    fallback = "unknown" if default_status == "audio" else default_status
    return VoiceprintContext(status=fallback, score=score)


@dataclass(frozen=True)
class _TextCommandPayload:
    cmd_id: str
    text: str
    voiceprint: VoiceprintContext = VoiceprintContext(status="text_ipc")
    is_follow_up: bool | None = None


@dataclass(frozen=True)
class _AudioCommandPayload:
    cmd_id: str
    audio_base64: str
    sample_rate: int
    channels: int
    encoding: str
    voiceprint: VoiceprintContext = VoiceprintContext(status="unknown")
    is_follow_up: bool | None = None


@dataclass
class _InFlightCommand:
    cmd_id: str
    command_text: str
    voiceprint: VoiceprintContext
    tool_name: str | None = None
    tool_tier: int | None = None
    completed_steps: list[str] = field(default_factory=list)


class _WsSession:
    def __init__(self, websocket: WebSocket) -> None:
        self._websocket = websocket
        self._send_lock = asyncio.Lock()
        self._active_task: asyncio.Task[None] | None = None
        self._expiry_task: asyncio.Task[None] | None = None
        self._transcribe_tasks: set[asyncio.Task[None]] = set()
        self._db_rpc_queue: asyncio.Queue[Callable[[], dict[str, object]]] = asyncio.Queue()
        self._db_rpc_task: asyncio.Task[None] | None = None
        self._current_command: _InFlightCommand | None = None
        self._pending_queue: deque[_TextCommandPayload | _AudioCommandPayload] = deque()
        self._pending_tool_requests: dict[str, asyncio.Future[dict[str, object]]] = {}
        self._os_tool_bridge_enabled = False
        self._session_timeout_seconds = float(DEFAULT_SESSION_TIMEOUT_SECONDS)
        self._computer_use_step_limit = DEFAULT_STEP_LIMIT
        self._runtime_config = RuntimeLlmConfig()
        self._speech_config = RuntimeSpeechConfig()
        self._memory = MEMORY_RUNTIME.resolve_current()

    @property
    def current_command(self) -> _InFlightCommand | None:
        return self._current_command

    def update_runtime_config(self, payload: dict[str, object]) -> None:
        self._runtime_config = RuntimeLlmConfig.from_ipc_payload(payload)
        self._speech_config = RuntimeSpeechConfig.from_ipc_payload(payload)
        capabilities = payload.get("capabilities")
        if isinstance(capabilities, dict) and "os_tool_bridge" in capabilities:
            self._os_tool_bridge_enabled = bool(capabilities.get("os_tool_bridge"))
        if "session_timeout_seconds" in payload:
            self._session_timeout_seconds = _parse_positive_timeout(
                payload.get("session_timeout_seconds"),
                self._session_timeout_seconds,
            )
        if "computer_use_step_limit" in payload:
            self._computer_use_step_limit = normalize_step_limit(
                payload.get("computer_use_step_limit"),
                self._computer_use_step_limit,
            )
        memory_cfg = payload.get("memory")
        if isinstance(memory_cfg, dict) and "session_timeout_seconds" in memory_cfg:
            self._session_timeout_seconds = _parse_positive_timeout(
                memory_cfg.get("session_timeout_seconds"),
                self._session_timeout_seconds,
            )
        self._schedule_proactive_expiry()

    def _schedule_proactive_expiry(self) -> None:
        if self._expiry_task is not None and not self._expiry_task.done():
            self._expiry_task.cancel()
        timeout_s = self._session_timeout_seconds

        async def _expire_after_idle() -> None:
            try:
                await asyncio.sleep(timeout_s + 0.005)
                await asyncio.to_thread(
                    self._memory.expire_if_idle, idle_timeout_seconds=timeout_s
                )
            except asyncio.CancelledError:
                raise
            except Exception:
                return

        with suppress(RuntimeError):
            self._expiry_task = asyncio.create_task(_expire_after_idle())

    def resolve_tool_response(self, payload: dict[str, object]) -> None:
        req_id = str(payload.get("request_id", ""))
        fut = self._pending_tool_requests.pop(req_id, None)
        if fut is not None and not fut.done():
            fut.set_result(payload)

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

    async def cancel_active_task(self, *, stop_expiry: bool = False) -> int:
        cleared = len(self._pending_queue)
        self._pending_queue.clear()
        if stop_expiry:
            if self._expiry_task is not None and not self._expiry_task.done():
                self._expiry_task.cancel()
                with suppress(asyncio.CancelledError):
                    await self._expiry_task
            self._expiry_task = None
            if self._db_rpc_task is not None and not self._db_rpc_task.done():
                self._db_rpc_task.cancel()
                with suppress(asyncio.CancelledError):
                    await self._db_rpc_task
            self._db_rpc_task = None
        for fut in list(self._pending_tool_requests.values()):
            if not fut.done():
                fut.cancel()
        self._pending_tool_requests.clear()
        pending_transcribe = [
            task for task in list(self._transcribe_tasks) if not task.done()
        ]
        for task in pending_transcribe:
            task.cancel()
        self._transcribe_tasks.clear()
        if pending_transcribe:
            await asyncio.gather(*pending_transcribe, return_exceptions=True)
        if self._active_task is not None and not self._active_task.done():
            self._active_task.cancel()
            with suppress(asyncio.CancelledError):
                await self._active_task
        self._active_task = None
        return cleared

    async def _request_os_tool(
        self, payload: dict[str, object]
    ) -> dict[str, object]:
        req_id = str(payload["request_id"])
        loop = asyncio.get_running_loop()
        fut: asyncio.Future[dict[str, object]] = loop.create_future()
        self._pending_tool_requests[req_id] = fut
        try:
            await self.send_json(payload)
            return await fut
        finally:
            self._pending_tool_requests.pop(req_id, None)

    @staticmethod
    def _build_os_tool_payload(
        request_id: str,
        tool_name: str,
        args: dict[str, object],
        label: str,
        *,
        language: str = "en",
    ) -> dict[str, object]:
        normalized_tool = tool_name.strip().lower()
        if normalized_tool == "set_system_setting":
            raw_op = args.get("setting") or args.get("operation")
        elif normalized_tool == "media_control":
            raw_op = args.get("operation") or args.get("action")
        else:
            raw_op = args.get("operation") or args.get("action") or args.get("setting")
        operation = str(raw_op) if raw_op is not None else None
        payload: dict[str, object] = {
            "type": "os.tool_request",
            "request_id": request_id,
            "tool_name": tool_name,
            "operation": operation,
            "action_label": label,
            "language": language,
            "arguments": args,
        }
        for optional_key in (
            "element_label",
            "element_role",
            "key",
            "modifiers",
            "text_input_focused",
            "text",
        ):
            if optional_key in args and args[optional_key] is not None:
                payload[optional_key] = args[optional_key]
        return payload

    @staticmethod
    def _format_step_label(step: ToolCallStep) -> str:
        args = sanitize_audit_mapping(step.tool_arguments) or {}
        if step.tool_name == "clipboard_action":
            op = str(args.get("operation") or "").strip()
            title = str(args.get("title") or "").strip()
            if op.lower() in {"notify", "notification", "show_notification"} and title:
                return f"{step.tool_name}({op}: {title})"
            return f"{step.tool_name}({op})" if op else step.tool_name
        target = (
            args.get("app_name")
            or args.get("path")
            or args.get("source_path")
            or args.get("dest_path")
            or args.get("input_path")
            or args.get("output_path")
            or args.get("item_path")
            or args.get("bundle_id")
            or args.get("setting")
            or args.get("vpn_name")
            or args.get("ssid")
            or args.get("device_name")
            or args.get("service")
            or args.get("host")
            or args.get("shortcut_name")
            or args.get("command")
            or args.get("url")
            or args.get("word")
            or args.get("destination")
            or args.get("album_name")
            or args.get("book_title")
            or args.get("podcast_name")
            or args.get("home_url")
            or args.get("target")
            or args.get("location")
            or args.get("mode")
            or args.get("browser")
            or args.get("folder")
            or args.get("recipient")
            or args.get("query")
            or args.get("goal")
            or args.get("title")
            or args.get("operation")
            or args.get("action")
            or ""
        )
        return f"{step.tool_name}({target})" if target else step.tool_name

    async def _dispatch_tool_steps_if_enabled(
        self,
        cmd_id: str,
        outcome: CommandOutcome,
        *,
        command_text: str = "",
        pending_clarification: PendingClarification | None = None,
    ) -> CommandOutcome:
        if (
            not self._os_tool_bridge_enabled
            or outcome.action != "tool_call"
            or not outcome.tool_steps
        ):
            return outcome

        completed_steps: list[str] = []
        chosen_target = outcome.chosen_target
        strict_voice_confirmed = False
        last_cu_outcome: CommandOutcome | None = None
        for index, step in enumerate(outcome.tool_steps, start=1):
            label = self._format_step_label(step)
            if self._current_command is not None:
                if not self._current_command.tool_name:
                    self._current_command.tool_name = step.tool_name
                elif step.tool_name not in self._current_command.tool_name.split(", "):
                    self._current_command.tool_name = (
                        f"{self._current_command.tool_name}, {step.tool_name}"
                    )
                self._current_command.tool_tier = max(
                    self._current_command.tool_tier or 0, step.tool_tier
                )
            args = dict(step.tool_arguments)
            if step.tool_name == "computer_use":
                goal = str(args.get("goal") or command_text or label).strip()
                app_name = str(args.get("app_name")).strip() if args.get("app_name") else None
                prior_step_count = len(completed_steps)

                def _record_cu_step(text_step: str) -> None:
                    completed_steps.append(text_step)
                    if self._current_command is not None:
                        self._current_command.completed_steps.append(text_step)

                cu_outcome = await _computer_use.run(
                    cmd_id=f"{cmd_id}-step-{index}",
                    goal=goal,
                    app_name=app_name,
                    language=outcome.language,
                    config=self._runtime_config,
                    step_limit=self._computer_use_step_limit,
                    request_os_tool=self._request_os_tool,
                    send_state=self.send_state,
                    on_step_completed=_record_cu_step,
                )
                if cu_outcome.strict_voice_confirmed:
                    strict_voice_confirmed = True
                if cu_outcome.chosen_target:
                    chosen_target = cu_outcome.chosen_target
                if cu_outcome.aborted or cu_outcome.handled_by == "error" or cu_outcome.error_code:
                    reply = cu_outcome.reply
                    if prior_step_count > 0:
                        prior_summary = "; ".join(completed_steps[:prior_step_count])
                        if prior_summary and prior_summary not in reply:
                            reply = f"{prior_summary}; {reply}"
                    return replace(
                        cu_outcome,
                        reply=reply,
                        chosen_target=chosen_target,
                        strict_voice_confirmed=strict_voice_confirmed,
                    )
                last_cu_outcome = cu_outcome
                if len(completed_steps) == prior_step_count and cu_outcome.reply:
                    completed_steps.append(cu_outcome.reply)
                    if self._current_command is not None:
                        self._current_command.completed_steps.append(cu_outcome.reply)
                continue
            tool_req_payload = self._build_os_tool_payload(
                f"{cmd_id}-step-{index}",
                step.tool_name,
                args,
                label,
                language=outcome.language,
            )
            response = await self._request_os_tool(tool_req_payload)
            status_str = str(response.get("status", "error"))
            summary = str(response.get("summary") or label)

            if status_str == "ambiguous":
                candidates = list(ClarificationCandidate.parse_list(response.get("candidates")))
                registry_allows_safe = (
                    _router.is_safe_rankable_tool(step.tool_name, args)
                    if hasattr(_router, "is_safe_rankable_tool")
                    else False
                )
                is_safe = bool(response.get("is_safe")) and registry_allows_safe
                rankable = bool(response.get("rankable"))
                if is_safe and (rankable or pending_clarification is not None) and candidates:
                    top = pick_top_candidate(candidates)
                    if top is not None:
                        top_label = top.label or label
                        cand_args = dict(args)
                        if isinstance(top.arguments, dict):
                            cand_args.update(top.arguments)
                        resolved_step = ToolCallStep(
                            tool_name=step.tool_name,
                            tool_arguments=cand_args,
                            tool_tier=step.tool_tier,
                        )
                        resolved_label = self._format_step_label(resolved_step)
                        resolved_payload = self._build_os_tool_payload(
                            f"{cmd_id}-step-{index}-resolved",
                            step.tool_name,
                            cand_args,
                            resolved_label,
                            language=outcome.language,
                        )
                        response = await self._request_os_tool(resolved_payload)
                        status_str = str(response.get("status", "error"))
                        resolved_summary = str(response.get("summary") or resolved_label)
                        if status_str == "executed":
                            chosen_target = top_label
                            summary = format_chosen_step_summary(
                                outcome.language, top_label, resolved_summary
                            )
                        else:
                            summary = resolved_summary
                elif pending_clarification is None and candidates:
                    labels = [c.label for c in candidates[:3]]
                    raw_question = str(response.get("question") or "").strip()
                    question = raw_question or format_clarifying_question(
                        outcome.language, labels
                    )
                    clarification = PendingClarification(
                        original_command=command_text or label,
                        question=question,
                        candidates=tuple(candidates),
                        tool_name=step.tool_name,
                        tool_arguments=args,
                        language=outcome.language,
                    )
                    return CommandOutcome(
                        handled_by="router",
                        action="clarifying_question",
                        language=outcome.language,
                        reply=question,
                        aborted=False,
                        tool_name=step.tool_name,
                        tool_tier=step.tool_tier,
                        slot_used=outcome.slot_used,
                        needs_follow_up=True,
                        clarification=clarification,
                        strict_voice_confirmed=strict_voice_confirmed,
                    )
                else:
                    return replace(
                        outcome,
                        reply=format_unresolved_clarification_reply(outcome.language),
                        aborted=False,
                        error_code="clarification_unresolved",
                        strict_voice_confirmed=strict_voice_confirmed,
                    )

            if str(response.get("confirmed_by") or "").strip().lower() in {
                "voice",
                "strict_voice",
            }:
                strict_voice_confirmed = True

            if status_str == "executed":
                completed_steps.append(summary)
                if self._current_command is not None:
                    self._current_command.completed_steps.append(summary)
                continue

            reported_completed = response.get("completed_steps")
            if isinstance(reported_completed, list) and reported_completed:
                completed_steps = [str(s) for s in reported_completed]
            if status_str == "timed_out":
                error_code = "confirmation_timed_out"
                aborted = True
            elif status_str == "rejected":
                error_code = "confirmation_rejected"
                aborted = True
            elif status_str == "category_locked":
                error_code = "category_locked"
                aborted = False
            else:
                error_code = "tool_error"
                aborted = False

            reply = format_stopped_step_reply(
                outcome.language,
                label=label,
                summary=summary,
                completed_steps=completed_steps,
            )
            return replace(
                outcome,
                reply=reply,
                aborted=aborted,
                error_code=error_code,
                chosen_target=chosen_target,
                strict_voice_confirmed=strict_voice_confirmed,
            )

        if last_cu_outcome is not None and len(outcome.tool_steps) == 1:
            summary_reply = last_cu_outcome.reply
        else:
            summary_reply = "; ".join(completed_steps) if completed_steps else outcome.reply
        if chosen_target and chosen_target not in summary_reply:
            summary_reply = format_chosen_reply_prefix(
                outcome.language, chosen_target, summary_reply
            )
        base_outcome = last_cu_outcome or outcome
        return replace(
            base_outcome,
            reply=summary_reply,
            chosen_target=chosen_target,
            strict_voice_confirmed=strict_voice_confirmed,
            tool_steps=outcome.tool_steps,
        )

    async def _run_router_safe(
        self,
        text: str,
        detected_language: str | None = None,
        *,
        session_turns: tuple[SessionTurn, ...] = (),
        pending_clarification: PendingClarification | None = None,
    ) -> CommandOutcome:
        try:
            return await _router.handle_command(
                text,
                self._runtime_config,
                detected_language=detected_language,
                session_turns=session_turns,
                pending_clarification=pending_clarification,
            )
        except asyncio.CancelledError:
            raise
        except Exception:
            lang = detect_dominant_language(text, detected_language)
            return CommandOutcome(
                handled_by="error",
                action="error",
                language=lang,
                reply=BrainError("provider_error", "unexpected runtime failure").owner_message(lang),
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

    async def _drain_queue(self) -> None:
        try:
            while self._pending_queue:
                item = self._pending_queue.popleft()
                try:
                    if isinstance(item, _TextCommandPayload):
                        await self._execute_command(item)
                    else:
                        await self._execute_audio_command(item)
                except asyncio.CancelledError:
                    raise
                except Exception as exc:
                    cmd_id = item.cmd_id
                    with suppress(WebSocketDisconnect, RuntimeError):
                        await self.send_json(
                            {
                                "type": "command.result",
                                "id": cmd_id,
                                "handled_by": "error",
                                "action": "error",
                                "language": "en",
                                "reply": f"Command execution failed: {exc}",
                                "aborted": False,
                                "error_code": "execution_error",
                            }
                        )
        finally:
            self._active_task = None

    def _ensure_queue_worker(self) -> None:
        if self._active_task is None or self._active_task.done():
            self._active_task = asyncio.create_task(self._drain_queue())

    async def start_command(
        self,
        cmd_id: str,
        text: str,
        *,
        voiceprint: VoiceprintContext = VoiceprintContext(status="text_ipc"),
        is_follow_up: bool | None = None,
    ) -> None:
        self._pending_queue.append(
            _TextCommandPayload(
                cmd_id=cmd_id,
                text=text,
                voiceprint=voiceprint,
                is_follow_up=is_follow_up,
            )
        )
        self._ensure_queue_worker()
        await asyncio.sleep(0)

    async def start_audio_command(self, request: _AudioCommandPayload) -> None:
        self._pending_queue.append(request)
        self._ensure_queue_worker()
        await asyncio.sleep(0)

    def start_audio_transcribe(self, payload: dict[str, object]) -> None:
        req_id = str(payload.get("id", ""))
        audio_base64 = str(payload.get("audio_base64") or "")
        sample_rate = _parse_int(payload.get("sample_rate"), 16_000)
        channels = _parse_int(payload.get("channels"), 1)
        encoding = str(payload.get("encoding") or "pcm_s16le").strip().lower()

        async def _run() -> None:
            result_payload: dict[str, object]
            try:
                if len(audio_base64) > _MAX_AUDIO_BASE64_BYTES:
                    raise SpeechError(
                        "stt_provider_error",
                        f"Audio payload exceeded safe limit ({_MAX_AUDIO_BASE64_BYTES} base64 bytes).",
                    )
                pcm_bytes = _speech.decode_encoded_pcm16(audio_base64, encoding=encoding)
                res = await _speech.transcribe_pcm16(
                    pcm_bytes,
                    self._speech_config.stt,
                    sample_rate=sample_rate,
                    channels=channels,
                )
                result_payload = {
                    "type": "audio.transcribe_result",
                    "id": req_id,
                    "text": res.text,
                    "language": res.language,
                    "error_code": None,
                    "error": None,
                }
            except asyncio.CancelledError:
                raise
            except SpeechError as err:
                result_payload = {
                    "type": "audio.transcribe_result",
                    "id": req_id,
                    "text": "",
                    "language": None,
                    "error_code": err.code,
                    "error": err.detail,
                }
            except Exception as exc:
                result_payload = {
                    "type": "audio.transcribe_result",
                    "id": req_id,
                    "text": "",
                    "language": None,
                    "error_code": "stt_provider_error",
                    "error": str(exc),
                }
            with suppress(WebSocketDisconnect, RuntimeError):
                await self.send_json(result_payload)

        task = asyncio.create_task(_run())
        self._transcribe_tasks.add(task)
        task.add_done_callback(self._transcribe_tasks.discard)

    def start_audio_synthesize(self, payload: dict[str, object]) -> None:
        req_id = str(payload.get("id", ""))
        text = str(payload.get("text") or "").strip()
        raw_lang = str(payload.get("language") or "").strip().lower()
        language = raw_lang if raw_lang in {"en", "ar"} else detect_dominant_language(text, None)
        force_local = bool(payload.get("force_local_piper", True))

        async def _run() -> None:
            result_payload: dict[str, object]
            if not text:
                result_payload = {
                    "type": "audio.synthesize_result",
                    "id": req_id,
                    "audio_base64": "",
                    "mime_type": "audio/wav",
                    "sample_rate": 0,
                    "channels": 0,
                    "engine": "none",
                    "error_code": "tts_error",
                    "error": "text cannot be empty",
                }
            else:
                audio = await self._try_synthesize_reply(
                    text,
                    language=language,
                    force_local_piper=force_local,
                )
                if audio is None:
                    result_payload = {
                        "type": "audio.synthesize_result",
                        "id": req_id,
                        "audio_base64": "",
                        "mime_type": "audio/wav",
                        "sample_rate": 0,
                        "channels": 0,
                        "engine": "none",
                        "error_code": "tts_error",
                        "error": "Piper TTS synthesis unavailable",
                    }
                else:
                    ipc_audio = audio.to_ipc_payload(req_id, text)
                    result_payload = {
                        "type": "audio.synthesize_result",
                        "id": req_id,
                        "audio_base64": ipc_audio["audio_base64"],
                        "mime_type": ipc_audio["mime_type"],
                        "sample_rate": audio.sample_rate,
                        "channels": audio.channels,
                        "engine": audio.engine,
                        "error_code": None,
                        "error": None,
                    }
            with suppress(WebSocketDisconnect, RuntimeError):
                await self.send_json(result_payload)

        task = asyncio.create_task(_run())
        self._transcribe_tasks.add(task)
        task.add_done_callback(self._transcribe_tasks.discard)

    @staticmethod
    def _derive_audit_outcome(outcome: CommandOutcome) -> str:
        if outcome.action == "clarifying_question":
            return "clarifying_question"
        if outcome.error_code == "confirmation_rejected":
            return "rejected"
        if outcome.error_code == "confirmation_timed_out":
            return "timed_out"
        if outcome.error_code == "category_locked":
            return "category_locked"
        if outcome.aborted or outcome.action == "abort":
            return "aborted"
        if outcome.handled_by == "error" or outcome.error_code is not None:
            return "error"
        return "success"

    async def _drain_db_rpc_queue(self) -> None:
        while True:
            fn = await self._db_rpc_queue.get()
            try:
                try:
                    result = await asyncio.to_thread(fn)
                except asyncio.CancelledError:
                    raise
                except Exception as exc:
                    result = {"type": "audit.error", "id": "", "error": str(exc)}
                with suppress(WebSocketDisconnect, RuntimeError):
                    await self.send_json(result)
            finally:
                self._db_rpc_queue.task_done()

    def start_db_rpc(self, fn: Callable[[], dict[str, object]]) -> None:
        self._db_rpc_queue.put_nowait(fn)
        if self._db_rpc_task is None or self._db_rpc_task.done():
            self._db_rpc_task = asyncio.create_task(self._drain_db_rpc_queue())

    def _record_turn_and_audit(
        self,
        *,
        cmd_id: str,
        command_text: str,
        voiceprint: VoiceprintContext,
        outcome: CommandOutcome,
        had_pending_clarification: bool = False,
    ) -> bool:
        target_summary = outcome.chosen_target
        if not target_summary and len(outcome.tool_steps) > 1:
            target_summary = "; ".join(
                self._format_step_label(step) for step in outcome.tool_steps
            )
        elif not target_summary and outcome.tool_arguments:
            target_summary = json.dumps(
                sanitize_audit_mapping(outcome.tool_arguments) or {},
                ensure_ascii=False,
            )
        elif not target_summary and outcome.tool_steps:
            target_summary = "; ".join(
                self._format_step_label(step) for step in outcome.tool_steps
            )

        tool_name = outcome.tool_name
        tool_tier = outcome.tool_tier
        if len(outcome.tool_steps) > 1:
            tool_name = ", ".join(dict.fromkeys(step.tool_name for step in outcome.tool_steps))
            tool_tier = max(step.tool_tier for step in outcome.tool_steps)

        audit_outcome = self._derive_audit_outcome(outcome)
        self._memory.append_audit_entry(
            cmd_id=cmd_id,
            command_text=command_text,
            voiceprint_status=voiceprint.status,
            voiceprint_score=voiceprint.score,
            handled_by=outcome.handled_by,
            action=outcome.action,
            tool_tier=tool_tier,
            tool_name=tool_name,
            action_summary=target_summary,
            outcome=audit_outcome,
            reply_text=outcome.reply,
            error_code=outcome.error_code,
        )

        wrote_session = False
        if outcome.action == "clarifying_question" and outcome.clarification is not None:
            self._memory.append_session_turn(
                cmd_id=cmd_id,
                command_text=command_text,
                reply_text=outcome.reply,
                tool_name=outcome.tool_name,
                target_summary=target_summary,
                idle_timeout_seconds=self._session_timeout_seconds,
            )
            self._memory.set_pending_clarification(
                outcome.clarification,
                idle_timeout_seconds=self._session_timeout_seconds,
            )
            wrote_session = True
        elif had_pending_clarification or audit_outcome == "aborted":
            self._memory.set_pending_clarification(
                None, idle_timeout_seconds=self._session_timeout_seconds
            )
            wrote_session = True
        if (
            outcome.action != "clarifying_question"
            and outcome.handled_by != "error"
            and audit_outcome == "success"
        ):
            self._memory.set_pending_clarification(
                None, idle_timeout_seconds=self._session_timeout_seconds
            )
            self._memory.append_session_turn(
                cmd_id=cmd_id,
                command_text=command_text,
                reply_text=outcome.reply,
                tool_name=outcome.tool_name,
                target_summary=target_summary,
                idle_timeout_seconds=self._session_timeout_seconds,
            )
            wrote_session = True

        return wrote_session

    def record_security_abort_audit(
        self,
        cmd_id: str,
        reply: str,
        *,
        reason: str = "host_abort",
        in_flight: _InFlightCommand | None = None,
    ) -> None:
        self._memory.set_pending_clarification(
            None, idle_timeout_seconds=self._session_timeout_seconds
        )
        clean_reason = reason.strip() or "host_abort"
        vp = (
            in_flight.voiceprint
            if in_flight is not None
            else VoiceprintContext(status="text_ipc")
        )
        command_text = (
            in_flight.command_text
            if in_flight is not None and in_flight.command_text
            else "[security.abort]"
        )
        steps_summary = (
            "; ".join(in_flight.completed_steps)
            if in_flight is not None and in_flight.completed_steps
            else ""
        )
        action_summary = (
            f"reason={clean_reason}; {steps_summary}"
            if steps_summary
            else f"reason={clean_reason}"
        )
        effective_cmd_id = (
            cmd_id
            or (in_flight.cmd_id if in_flight is not None else "")
            or "security-abort"
        )
        self._memory.append_audit_entry(
            cmd_id=effective_cmd_id,
            command_text=command_text,
            voiceprint_status=vp.status,
            voiceprint_score=vp.score,
            handled_by="safety",
            action="abort",
            tool_tier=in_flight.tool_tier if in_flight is not None else None,
            tool_name=in_flight.tool_name if in_flight is not None else None,
            action_summary=action_summary,
            outcome="aborted",
            reply_text=reply,
            error_code=clean_reason,
        )

    def get_session_status_payload(self) -> dict[str, object]:
        try:
            turns = self._memory.load_active_session_turns(
                idle_timeout_seconds=self._session_timeout_seconds
            )
            pending = self._memory.get_active_clarification(
                idle_timeout_seconds=self._session_timeout_seconds
            )
        except (ValueError, sqlite3.Error) as exc:
            return {"type": "audit.error", "id": "", "error": str(exc)}
        return {
            "type": "session.status",
            "idle_timeout_seconds": self._session_timeout_seconds,
            "turn_count": len(turns),
            "has_pending_clarification": pending is not None,
        }

    def query_audit_payload(self, payload: dict[str, object]) -> dict[str, object]:
        req_id = str(payload.get("id", ""))
        try:
            res = self._memory.query_audit_entries(
                search=_opt_str(payload, "search"),
                outcome=_opt_str(payload, "outcome"),
                voiceprint_status=_opt_str(payload, "voiceprint_status"),
                tool_name=_opt_str(payload, "tool_name"),
                start_at=_opt_str(payload, "start_at"),
                end_at=_opt_str(payload, "end_at"),
                limit=_parse_int(payload.get("limit"), 100),
                offset=_parse_int(payload.get("offset"), 0),
            )
        except (ValueError, sqlite3.Error) as exc:
            return {"type": "audit.error", "id": req_id, "error": str(exc)}
        return {
            "type": "audit.query_result",
            "id": req_id,
            **res.to_dict(),
        }

    def purge_audit_payload(self, payload: dict[str, object]) -> dict[str, object]:
        req_id = str(payload.get("id", ""))
        if payload.get("owner_confirmed") is not True:
            return {
                "type": "audit.error",
                "id": req_id,
                "error": "Audit Log purge requires explicit Owner confirmation.",
            }
        scope = str(payload.get("scope") or "").strip().lower()
        if scope not in ("all", "date_range"):
            return {
                "type": "audit.error",
                "id": req_id,
                "error": f"Unsupported purge scope: {scope}",
            }
        try:
            deleted = self._memory.purge_audit_entries(
                scope=scope,  # type: ignore[arg-type]
                start_at=_opt_str(payload, "start_at"),
                end_at=_opt_str(payload, "end_at"),
            )
        except (ValueError, sqlite3.Error) as exc:
            return {"type": "audit.error", "id": req_id, "error": str(exc)}
        return {
            "type": "audit.purge_result",
            "id": req_id,
            "scope": scope,
            "deleted": deleted,
        }

    def append_audit_payload(self, payload: dict[str, object]) -> dict[str, object]:
        req_id = str(payload.get("id", ""))
        raw_score = payload.get("voiceprint_score")
        score = (
            float(raw_score)
            if not isinstance(raw_score, bool)
            and isinstance(raw_score, (int, float))
            and math.isfinite(raw_score)
            else None
        )
        try:
            self._memory.append_audit_entry(
                cmd_id=str(payload.get("cmd_id") or ""),
                command_text=str(payload.get("command_text") or ""),
                voiceprint_status=str(payload.get("voiceprint_status") or "unknown"),
                voiceprint_score=score,
                handled_by=str(payload.get("handled_by") or "host"),
                action=str(payload.get("action") or "event"),
                outcome=str(payload.get("outcome") or "success"),
                reply_text=str(payload.get("reply_text") or ""),
                error_code=_opt_str(payload, "error_code"),
            )
        except (ValueError, sqlite3.Error) as exc:
            return {"type": "audit.error", "id": req_id, "error": str(exc)}
        return {"type": "audit.append_result", "id": req_id, "ok": True}

    async def _route_and_record_command(
        self,
        *,
        cmd_id: str,
        command_text: str,
        detected_language: str | None,
        voiceprint: VoiceprintContext,
        audit_command_text: str | None = None,
        is_follow_up: bool | None = None,
    ) -> CommandOutcome:
        active_turns = tuple(
            await asyncio.to_thread(
                self._memory.load_active_session_turns,
                idle_timeout_seconds=self._session_timeout_seconds,
            )
        )
        if is_follow_up is False:
            await asyncio.to_thread(
                self._memory.set_pending_clarification,
                None,
                idle_timeout_seconds=self._session_timeout_seconds,
            )
            self._schedule_proactive_expiry()
            pending_clarification = None
        else:
            pending_clarification = await asyncio.to_thread(
                self._memory.get_active_clarification,
                idle_timeout_seconds=self._session_timeout_seconds,
            )
        outcome = await self._run_router_safe(
            command_text,
            detected_language=detected_language,
            session_turns=active_turns,
            pending_clarification=pending_clarification,
        )
        if self._current_command is not None:
            if outcome.tool_name:
                self._current_command.tool_name = outcome.tool_name
            if outcome.tool_tier is not None:
                self._current_command.tool_tier = outcome.tool_tier
        outcome = await self._dispatch_tool_steps_if_enabled(
            cmd_id,
            outcome,
            command_text=command_text,
            pending_clarification=pending_clarification,
        )
        wrote_session = await asyncio.to_thread(
            self._record_turn_and_audit,
            cmd_id=cmd_id,
            command_text=audit_command_text or command_text,
            voiceprint=voiceprint.with_strict_upgrade(outcome.strict_voice_confirmed),
            outcome=outcome,
            had_pending_clarification=pending_clarification is not None,
        )
        if wrote_session:
            self._schedule_proactive_expiry()
        return outcome

    async def _execute_command(self, item: _TextCommandPayload) -> None:
        cmd_id = item.cmd_id
        text = item.text
        self._current_command = _InFlightCommand(
            cmd_id=cmd_id,
            command_text=text,
            voiceprint=item.voiceprint,
        )
        try:
            await self.send_state("listening", transcript=text)
            await self.send_state("thinking", transcript=text)
            outcome = await self._route_and_record_command(
                cmd_id=cmd_id,
                command_text=text,
                detected_language=None,
                voiceprint=item.voiceprint,
                is_follow_up=item.is_follow_up,
            )
            await self.send_state("acting", transcript=text, detail=outcome.reply)
            if outcome.action == "clarifying_question":
                audio = await self._try_synthesize_reply(
                    outcome.reply,
                    language=outcome.language,
                    force_local_piper=False,
                )
                if audio is not None:
                    outcome = replace(
                        outcome,
                        tts_engine=audio.engine,
                        tts_fallback_used=audio.fallback_used,
                    )
                    await self.send_json(audio.to_ipc_payload(cmd_id, outcome.reply))
            await self.send_json(outcome.to_ipc_payload(cmd_id))
            await self.send_state("standby")
        finally:
            self._current_command = None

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
            await self.send_json(audio.to_ipc_payload(cmd_id, outcome.reply))
        else:
            outcome = replace(outcome, transcript=transcript)

        await self.send_json(outcome.to_ipc_payload(cmd_id))
        await self.send_state("standby")

    async def _execute_audio_command(self, request: _AudioCommandPayload) -> None:
        self._current_command = _InFlightCommand(
            cmd_id=request.cmd_id,
            command_text="[audio_command]",
            voiceprint=request.voiceprint,
        )
        try:
            await self.send_state("listening", transcript="", detail="Transcribing...")
            if len(request.audio_base64) > _MAX_AUDIO_BASE64_BYTES:
                err_lang = "en"
                err = SpeechError(
                    "stt_provider_error",
                    f"Audio payload exceeded safe limit ({_MAX_AUDIO_BASE64_BYTES} base64 bytes).",
                )
                outcome = CommandOutcome(
                    handled_by="error",
                    action="stt_error",
                    language=err_lang,
                    reply=err.owner_message(err_lang),
                    aborted=False,
                    error_code=err.code,
                    transcript="",
                )
                wrote_session = await asyncio.to_thread(
                    self._record_turn_and_audit,
                    cmd_id=request.cmd_id,
                    command_text="[audio_payload_too_large]",
                    voiceprint=request.voiceprint,
                    outcome=outcome,
                )
                if wrote_session:
                    self._schedule_proactive_expiry()
                await self._finalize_audio_command(
                    request.cmd_id, "", outcome, force_local_piper=True
                )
                return
            try:
                transcript_res = await _speech.transcribe_encoded_audio(
                    request.audio_base64,
                    self._speech_config.stt,
                    encoding=request.encoding,
                    sample_rate=request.sample_rate,
                    channels=request.channels,
                )
            except asyncio.CancelledError:
                raise
            except SpeechError as err:
                err_lang = "en"
                outcome = CommandOutcome(
                    handled_by="error",
                    action="stt_error",
                    language=err_lang,
                    reply=err.owner_message(err_lang),
                    aborted=False,
                    error_code=err.code,
                    transcript="",
                )
                wrote_session = await asyncio.to_thread(
                    self._record_turn_and_audit,
                    cmd_id=request.cmd_id,
                    command_text="[audio_stt_error]",
                    voiceprint=request.voiceprint,
                    outcome=outcome,
                )
                if wrote_session:
                    self._schedule_proactive_expiry()
                await self._finalize_audio_command(
                    request.cmd_id, "", outcome, force_local_piper=True
                )
                return

            if self._current_command is not None and transcript_res.text:
                self._current_command.command_text = transcript_res.text

            await self.send_state(
                "thinking",
                transcript=transcript_res.text,
                detail="Routing command...",
            )
            outcome = await self._route_and_record_command(
                cmd_id=request.cmd_id,
                command_text=transcript_res.text,
                detected_language=transcript_res.language,
                voiceprint=request.voiceprint,
                audit_command_text=transcript_res.text or "[empty_transcript]",
                is_follow_up=request.is_follow_up,
            )
            await self._finalize_audio_command(
                request.cmd_id,
                transcript_res.text,
                outcome,
                force_local_piper=(outcome.handled_by == "error"),
            )
        finally:
            self._current_command = None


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
            try:
                payload = await websocket.receive_json()
            except WebSocketDisconnect:
                return
            except (ValueError, TypeError):
                await session.send_json(
                    {
                        "type": "error",
                        "error_code": "invalid_payload",
                        "error": "WebSocket payload must be valid JSON.",
                    }
                )
                continue
            if not isinstance(payload, dict):
                await session.send_json(
                    {
                        "type": "error",
                        "error_code": "invalid_payload",
                        "error": "WebSocket payload must be a JSON object.",
                    }
                )
                continue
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
                vp = _resolve_voiceprint_context(payload, default_status="text_ipc")
                raw_follow_up = payload.get("is_follow_up")
                await session.start_command(
                    cmd_id,
                    text,
                    voiceprint=vp,
                    is_follow_up=(
                        raw_follow_up if isinstance(raw_follow_up, bool) else None
                    ),
                )
                continue

            if msg_type == "audio.command_stream":
                vp = _resolve_voiceprint_context(payload, default_status="audio")
                raw_follow_up = payload.get("is_follow_up")
                req = _AudioCommandPayload(
                    cmd_id=str(payload.get("id", "")),
                    audio_base64=str(payload.get("audio_base64") or ""),
                    sample_rate=_parse_int(payload.get("sample_rate"), 16_000),
                    channels=_parse_int(payload.get("channels"), 1),
                    encoding=str(payload.get("encoding") or "pcm_s16le").strip().lower(),
                    voiceprint=vp,
                    is_follow_up=(
                        raw_follow_up if isinstance(raw_follow_up, bool) else None
                    ),
                )
                await session.start_audio_command(req)
                continue

            if msg_type == "audio.transcribe":
                session.start_audio_transcribe(payload)
                continue

            if msg_type == "audio.synthesize":
                session.start_audio_synthesize(payload)
                continue

            if msg_type == "os.tool_response":
                session.resolve_tool_response(payload)
                continue

            if msg_type == "session.status":
                session.start_db_rpc(session.get_session_status_payload)
                continue

            if msg_type == "audit.query":
                session.start_db_rpc(
                    lambda p=payload: session.query_audit_payload(p)
                )
                continue

            if msg_type == "audit.purge":
                session.start_db_rpc(
                    lambda p=payload: session.purge_audit_payload(p)
                )
                continue

            if msg_type == "audit.append":
                session.start_db_rpc(
                    lambda p=payload: session.append_audit_payload(p)
                )
                continue

            if msg_type == "security.abort":
                in_flight = session.current_command
                await session.cancel_active_task()
                cmd_id = str(payload.get("id", ""))
                abort_reason = str(payload.get("reason") or "host_abort").strip() or "host_abort"
                abort_lang = (
                    detect_dominant_language(in_flight.command_text, None)
                    if in_flight is not None and in_flight.command_text
                    else "en"
                )
                await session.send_state(
                    "standby",
                    detail="تم الإيقاف." if abort_lang == "ar" else "Aborted",
                )
                abort_outcome = (
                    _router.abort_outcome()
                    if hasattr(_router, "abort_outcome") and abort_lang == "en"
                    else CommandOutcome(
                        handled_by="fast_path",
                        action="abort",
                        language=abort_lang,
                        reply="تم الإيقاف." if abort_lang == "ar" else "Stopped.",
                        aborted=True,
                    )
                )
                await asyncio.to_thread(
                    session.record_security_abort_audit,
                    cmd_id,
                    abort_outcome.reply,
                    reason=abort_reason,
                    in_flight=in_flight,
                )
                session._schedule_proactive_expiry()
                await session.send_json(abort_outcome.to_ipc_payload(cmd_id))
                continue

            await session.send_json(
                {
                    "type": "error",
                    "error_code": "unknown_message_type",
                    "error": f"Unsupported message type: {msg_type!r}",
                }
            )
    except WebSocketDisconnect:
        return
    finally:
        await session.cancel_active_task(stop_expiry=True)


def run_server(host: str = "127.0.0.1", port: int = 0) -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind((host, port))
    sock.listen(128)
    actual_port = sock.getsockname()[1]

    config = uvicorn.Config(app, host=host, port=actual_port, log_level="warning")
    server = uvicorn.Server(config)
    _start_parent_watchdog(server)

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
