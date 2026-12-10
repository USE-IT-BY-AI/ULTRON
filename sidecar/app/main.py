import argparse
import asyncio
from collections import deque
from contextlib import suppress
from dataclasses import dataclass, replace
import hmac
import inspect
import json
import os
import socket
import sys

from fastapi import FastAPI, WebSocket, WebSocketDisconnect, status
import uvicorn

from app.brain.llm_client import BrainError, RuntimeLlmConfig, ToolCallStep, pick_top_candidate
from app.memory.store import (
    DEFAULT_SESSION_TIMEOUT_SECONDS,
    ClarificationCandidate,
    MemoryStore,
    PendingClarification,
    SessionTurn,
    default_memory_db_path,
)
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


def _parse_nonneg_float(raw: object, default: float) -> float:
    if isinstance(raw, bool):
        return default
    if isinstance(raw, (int, float)):
        val = float(raw)
        return val if val >= 0.0 else default
    if isinstance(raw, str):
        try:
            val = float(raw.strip())
            return val if val >= 0.0 else default
        except ValueError:
            return default
    return default


def _parse_optional_score(raw: object) -> float | None:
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


def _resolve_voiceprint_fields(
    payload: dict[str, object], *, default_status: str
) -> tuple[str, float | None]:
    score = _parse_optional_score(payload.get("voiceprint_score"))
    raw_status = payload.get("voiceprint_status")
    if isinstance(raw_status, str) and raw_status.strip():
        return raw_status.strip(), score
    return ("unknown" if default_status == "audio" else default_status), score


def _get_memory_store() -> MemoryStore:
    db_path = default_memory_db_path().resolve()
    clock_ms = getattr(app.state, "memory_clock_ms", None)
    cache: dict[tuple[str, int], MemoryStore] = getattr(app.state, "_memory_stores", {})
    key = (str(db_path), id(clock_ms) if clock_ms is not None else 0)
    if key not in cache:
        if clock_ms is not None:
            cache[key] = MemoryStore(db_path=db_path, clock_ms=clock_ms)
        else:
            cache[key] = MemoryStore(db_path=db_path)
        app.state._memory_stores = cache
    return cache[key]


@dataclass(frozen=True)
class _TextCommandPayload:
    cmd_id: str
    text: str
    voiceprint_status: str = "text_ipc"
    voiceprint_score: float | None = None


@dataclass(frozen=True)
class _AudioCommandPayload:
    cmd_id: str
    audio_base64: str
    sample_rate: int
    channels: int
    encoding: str
    voiceprint_status: str = "unknown"
    voiceprint_score: float | None = None


class _WsSession:
    def __init__(self, websocket: WebSocket) -> None:
        self._websocket = websocket
        self._send_lock = asyncio.Lock()
        self._active_task: asyncio.Task[None] | None = None
        self._pending_queue: deque[_TextCommandPayload | _AudioCommandPayload] = deque()
        self._pending_tool_requests: dict[str, asyncio.Future[dict[str, object]]] = {}
        self._os_tool_bridge_enabled = False
        self._session_timeout_seconds = float(DEFAULT_SESSION_TIMEOUT_SECONDS)
        self._runtime_config = RuntimeLlmConfig()
        self._speech_config = RuntimeSpeechConfig()
        self._memory = _get_memory_store()

    def update_runtime_config(self, payload: dict[str, object]) -> None:
        self._runtime_config = RuntimeLlmConfig.from_ipc_payload(payload)
        self._speech_config = RuntimeSpeechConfig.from_ipc_payload(payload)
        capabilities = payload.get("capabilities")
        if isinstance(capabilities, dict) and "os_tool_bridge" in capabilities:
            self._os_tool_bridge_enabled = bool(capabilities.get("os_tool_bridge"))
        if "session_timeout_seconds" in payload:
            self._session_timeout_seconds = _parse_nonneg_float(
                payload.get("session_timeout_seconds"),
                self._session_timeout_seconds,
            )
        memory_cfg = payload.get("memory")
        if isinstance(memory_cfg, dict) and "session_timeout_seconds" in memory_cfg:
            self._session_timeout_seconds = _parse_nonneg_float(
                memory_cfg.get("session_timeout_seconds"),
                self._session_timeout_seconds,
            )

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

    async def cancel_active_task(self) -> int:
        cleared = len(self._pending_queue)
        self._pending_queue.clear()
        for fut in list(self._pending_tool_requests.values()):
            if not fut.done():
                fut.cancel()
        self._pending_tool_requests.clear()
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
        request_id: str, tool_name: str, args: dict[str, object], label: str
    ) -> dict[str, object]:
        raw_op = args.get("operation")
        operation = str(raw_op) if raw_op is not None else None
        payload: dict[str, object] = {
            "type": "os.tool_request",
            "request_id": request_id,
            "tool_name": tool_name,
            "operation": operation,
            "action_label": label,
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
        args = step.tool_arguments
        target = (
            args.get("app_name")
            or args.get("path")
            or args.get("recipient")
            or args.get("setting")
            or args.get("query")
            or args.get("goal")
            or args.get("title")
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
    ) -> tuple[CommandOutcome, bool]:
        if (
            not self._os_tool_bridge_enabled
            or outcome.action != "tool_call"
            or not outcome.tool_steps
        ):
            return outcome, False

        completed_steps: list[str] = []
        chosen_target = outcome.chosen_target
        strict_voice_confirmed = False
        for index, step in enumerate(outcome.tool_steps, start=1):
            label = self._format_step_label(step)
            args = dict(step.tool_arguments)
            tool_req_payload = self._build_os_tool_payload(
                f"{cmd_id}-step-{index}", step.tool_name, args, label
            )
            response = await self._request_os_tool(tool_req_payload)
            status_str = str(response.get("status", "error"))
            summary = str(response.get("summary") or label)

            if status_str == "ambiguous":
                candidates = list(ClarificationCandidate.parse_list(response.get("candidates")))
                is_safe = bool(response.get("is_safe"))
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
                        )
                        response = await self._request_os_tool(resolved_payload)
                        status_str = str(response.get("status", "error"))
                        resolved_summary = str(response.get("summary") or resolved_label)
                        if status_str == "executed":
                            chosen_target = top_label
                            if outcome.language == "ar":
                                summary = f"تم اختيار '{top_label}': {resolved_summary}"
                            else:
                                summary = f"Chose '{top_label}': {resolved_summary}"
                        else:
                            summary = resolved_summary
                elif pending_clarification is None and candidates:
                    labels = [c.label for c in candidates[:3]]
                    raw_question = str(response.get("question") or "").strip()
                    if raw_question:
                        question = raw_question
                    elif outcome.language == "ar":
                        opts = " أم ".join(labels)
                        question = f"أي هدف تقصد: {opts}؟"
                    else:
                        opts = " or ".join(labels)
                        question = f"Which target did you mean: {opts}?"
                    clarification = PendingClarification(
                        original_command=command_text or label,
                        question=question,
                        candidates=tuple(candidates),
                        tool_name=step.tool_name,
                        tool_arguments=args,
                        language=outcome.language,
                    )
                    return (
                        CommandOutcome(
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
                        ),
                        strict_voice_confirmed,
                    )
                else:
                    if outcome.language == "ar":
                        reply = "تعذر تحديد الهدف بدقة بعد سؤال التوضيح. يرجى إعادة المحاولة بتفصيل أكثر."
                    else:
                        reply = "Target remains ambiguous after clarification. Please restate with a specific target."
                    return (
                        replace(
                            outcome,
                            reply=reply,
                            aborted=False,
                            error_code="clarification_unresolved",
                        ),
                        strict_voice_confirmed,
                    )

            if str(response.get("confirmed_by") or "").strip().lower() == "voice":
                strict_voice_confirmed = True

            if status_str == "executed":
                completed_steps.append(summary)
                continue

            reported_completed = response.get("completed_steps")
            if isinstance(reported_completed, list) and reported_completed:
                completed_steps = [str(s) for s in reported_completed]
            completed_text = ", ".join(completed_steps) if completed_steps else "none"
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

            if outcome.language == "ar":
                completed_ar = ", ".join(completed_steps) if completed_steps else "لا شيء"
                reply = (
                    f"تم إيقاف تنفيذ '{label}' ({summary}). "
                    f"ما اكتمل قبل التوقف: {completed_ar}."
                )
            else:
                reply = (
                    f"Stopped at '{label}' ({summary}). "
                    f"Completed before stopping: {completed_text}."
                )
            return (
                replace(
                    outcome,
                    reply=reply,
                    aborted=aborted,
                    error_code=error_code,
                ),
                strict_voice_confirmed,
            )

        summary_reply = "; ".join(completed_steps) if completed_steps else outcome.reply
        if chosen_target and chosen_target not in summary_reply:
            if outcome.language == "ar":
                summary_reply = f"تم اختيار '{chosen_target}': {summary_reply}"
            else:
                summary_reply = f"Chosen '{chosen_target}': {summary_reply}"
        return (
            replace(outcome, reply=summary_reply, chosen_target=chosen_target),
            strict_voice_confirmed,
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
            params = inspect.signature(_router.handle_command).parameters
            if "session_turns" in params or any(
                p.kind == inspect.Parameter.VAR_KEYWORD for p in params.values()
            ):
                return await _router.handle_command(
                    text,
                    self._runtime_config,
                    detected_language=detected_language,
                    session_turns=session_turns,
                    pending_clarification=pending_clarification,
                )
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

    async def _drain_queue(self) -> None:
        try:
            while self._pending_queue:
                item = self._pending_queue.popleft()
                if isinstance(item, _TextCommandPayload):
                    await self._execute_command(item)
                else:
                    await self._execute_audio_command(item)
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
        voiceprint_status: str = "text_ipc",
        voiceprint_score: float | None = None,
    ) -> None:
        self._pending_queue.append(
            _TextCommandPayload(
                cmd_id=cmd_id,
                text=text,
                voiceprint_status=voiceprint_status,
                voiceprint_score=voiceprint_score,
            )
        )
        self._ensure_queue_worker()
        await asyncio.sleep(0)

    async def start_audio_command(self, request: _AudioCommandPayload) -> None:
        self._pending_queue.append(request)
        self._ensure_queue_worker()
        await asyncio.sleep(0)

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

    def _record_turn_and_audit(
        self,
        *,
        cmd_id: str,
        command_text: str,
        voiceprint_status: str,
        voiceprint_score: float | None,
        outcome: CommandOutcome,
        had_pending_clarification: bool = False,
    ) -> None:
        target_summary = outcome.chosen_target
        if not target_summary and outcome.tool_arguments:
            target_summary = json.dumps(outcome.tool_arguments, ensure_ascii=False)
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
            voiceprint_status=voiceprint_status,
            voiceprint_score=voiceprint_score,
            handled_by=outcome.handled_by,
            action=outcome.action,
            tool_tier=tool_tier,
            tool_name=tool_name,
            action_summary=target_summary,
            outcome=audit_outcome,
            reply_text=outcome.reply,
            error_code=outcome.error_code,
        )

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
        elif had_pending_clarification or audit_outcome == "aborted":
            self._memory.set_pending_clarification(
                None, idle_timeout_seconds=self._session_timeout_seconds
            )
        if outcome.action != "clarifying_question" and outcome.handled_by != "error" and audit_outcome == "success":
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

    def record_security_abort_audit(self, cmd_id: str, reply: str) -> None:
        self._memory.set_pending_clarification(
            None, idle_timeout_seconds=self._session_timeout_seconds
        )
        self._memory.append_audit_entry(
            cmd_id=cmd_id or "security-abort",
            command_text="[security.abort]",
            voiceprint_status="text_ipc",
            voiceprint_score=None,
            handled_by="safety",
            action="abort",
            outcome="aborted",
            reply_text=reply,
        )

    def get_session_status_payload(self) -> dict[str, object]:
        turns = self._memory.load_active_session_turns(
            idle_timeout_seconds=self._session_timeout_seconds
        )
        pending = self._memory.get_active_clarification(
            idle_timeout_seconds=self._session_timeout_seconds
        )
        return {
            "type": "session.status",
            "idle_timeout_seconds": self._session_timeout_seconds,
            "turn_count": len(turns),
            "has_pending_clarification": pending is not None,
        }

    def query_audit_payload(self, payload: dict[str, object]) -> dict[str, object]:
        res = self._memory.query_audit_entries(
            search=str(payload["search"]) if payload.get("search") is not None else None,
            outcome=str(payload["outcome"]) if payload.get("outcome") is not None else None,
            voiceprint_status=(
                str(payload["voiceprint_status"])
                if payload.get("voiceprint_status") is not None
                else None
            ),
            tool_name=(
                str(payload["tool_name"]) if payload.get("tool_name") is not None else None
            ),
            start_at=(
                str(payload["start_at"]) if payload.get("start_at") is not None else None
            ),
            end_at=str(payload["end_at"]) if payload.get("end_at") is not None else None,
            limit=_parse_int(payload.get("limit"), 100),
            offset=_parse_int(payload.get("offset"), 0),
        )
        return {
            "type": "audit.query_result",
            "id": str(payload.get("id", "")),
            **res.to_dict(),
        }

    def purge_audit_payload(self, payload: dict[str, object]) -> dict[str, object]:
        req_id = str(payload.get("id", ""))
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
                start_at=(
                    str(payload["start_at"])
                    if payload.get("start_at") is not None
                    else None
                ),
                end_at=(
                    str(payload["end_at"]) if payload.get("end_at") is not None else None
                ),
            )
        except ValueError as exc:
            return {"type": "audit.error", "id": req_id, "error": str(exc)}
        return {
            "type": "audit.purge_result",
            "id": req_id,
            "scope": scope,
            "deleted": deleted,
        }

    async def _route_and_record_command(
        self,
        *,
        cmd_id: str,
        command_text: str,
        detected_language: str | None,
        voiceprint_status: str,
        voiceprint_score: float | None,
        audit_command_text: str | None = None,
    ) -> CommandOutcome:
        active_turns = tuple(
            self._memory.load_active_session_turns(
                idle_timeout_seconds=self._session_timeout_seconds
            )
        )
        pending_clarification = self._memory.get_active_clarification(
            idle_timeout_seconds=self._session_timeout_seconds
        )
        outcome = await self._run_router_safe(
            command_text,
            detected_language=detected_language,
            session_turns=active_turns,
            pending_clarification=pending_clarification,
        )
        outcome, strict_voice_confirmed = await self._dispatch_tool_steps_if_enabled(
            cmd_id,
            outcome,
            command_text=command_text,
            pending_clarification=pending_clarification,
        )
        effective_vp_status = (
            "verified_strict" if strict_voice_confirmed else voiceprint_status
        )
        self._record_turn_and_audit(
            cmd_id=cmd_id,
            command_text=audit_command_text or command_text,
            voiceprint_status=effective_vp_status,
            voiceprint_score=voiceprint_score,
            outcome=outcome,
            had_pending_clarification=pending_clarification is not None,
        )
        return outcome

    async def _execute_command(self, item: _TextCommandPayload) -> None:
        cmd_id = item.cmd_id
        text = item.text
        await self.send_state("listening", transcript=text)
        await self.send_state("thinking", transcript=text)
        outcome = await self._route_and_record_command(
            cmd_id=cmd_id,
            command_text=text,
            detected_language=None,
            voiceprint_status=item.voiceprint_status,
            voiceprint_score=item.voiceprint_score,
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
        await self.send_state("listening", transcript="", detail="Transcribing...")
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
            outcome = CommandOutcome(
                handled_by="error",
                action="stt_error",
                language="en",
                reply=err.owner_message("en"),
                aborted=False,
                error_code=err.code,
                transcript="",
            )
            self._record_turn_and_audit(
                cmd_id=request.cmd_id,
                command_text="[audio_stt_error]",
                voiceprint_status=request.voiceprint_status,
                voiceprint_score=request.voiceprint_score,
                outcome=outcome,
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
        outcome = await self._route_and_record_command(
            cmd_id=request.cmd_id,
            command_text=transcript_res.text,
            detected_language=transcript_res.language,
            voiceprint_status=request.voiceprint_status,
            voiceprint_score=request.voiceprint_score,
            audit_command_text=transcript_res.text or "[empty_transcript]",
        )
        await self._finalize_audio_command(
            request.cmd_id,
            transcript_res.text,
            outcome,
            force_local_piper=(outcome.handled_by == "error"),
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
                vp_status, vp_score = _resolve_voiceprint_fields(
                    payload, default_status="text_ipc"
                )
                await session.start_command(
                    cmd_id,
                    text,
                    voiceprint_status=vp_status,
                    voiceprint_score=vp_score,
                )
                continue

            if msg_type == "audio.command_stream":
                vp_status, vp_score = _resolve_voiceprint_fields(
                    payload, default_status="audio"
                )
                req = _AudioCommandPayload(
                    cmd_id=str(payload.get("id", "")),
                    audio_base64=str(payload.get("audio_base64") or ""),
                    sample_rate=_parse_int(payload.get("sample_rate"), 16_000),
                    channels=_parse_int(payload.get("channels"), 1),
                    encoding=str(payload.get("encoding") or "pcm_s16le").strip().lower(),
                    voiceprint_status=vp_status,
                    voiceprint_score=vp_score,
                )
                await session.start_audio_command(req)
                continue

            if msg_type == "os.tool_response":
                session.resolve_tool_response(payload)
                continue

            if msg_type == "session.status":
                await session.send_json(session.get_session_status_payload())
                continue

            if msg_type == "audit.query":
                await session.send_json(session.query_audit_payload(payload))
                continue

            if msg_type == "audit.purge":
                await session.send_json(session.purge_audit_payload(payload))
                continue

            if msg_type == "security.abort":
                await session.cancel_active_task()
                cmd_id = str(payload.get("id", ""))
                await session.send_state("standby", detail="Aborted")
                abort_outcome = (
                    _router.abort_outcome()
                    if hasattr(_router, "abort_outcome")
                    else CommandOutcome(
                        handled_by="fast_path",
                        action="abort",
                        language="en",
                        reply="Stopped.",
                        aborted=True,
                    )
                )
                session.record_security_abort_audit(cmd_id, abort_outcome.reply)
                await session.send_json(abort_outcome.to_ipc_payload(cmd_id))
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
