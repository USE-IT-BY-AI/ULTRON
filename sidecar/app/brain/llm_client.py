from collections.abc import Sequence
from dataclasses import dataclass
import json
from typing import Literal

import httpx

from app.memory.store import PendingClarification, SessionTurn
from app.speech.http_utils import is_valid_http_url, sanitize_secret
from app.tools.registry import ToolRegistry

ProviderName = Literal[
    "openrouter", "gemini", "openai", "claude", "groq", "custom"
]

_PROVIDER_PREFIXES: dict[str, str] = {
    "openrouter": "openrouter/",
    "gemini": "gemini/",
    "openai": "openai/",
    "claude": "anthropic/",
    "groq": "groq/",
    "custom": "openai/",
}

SUPPORTED_PROVIDERS = frozenset(_PROVIDER_PREFIXES)

CORE_SYSTEM_PROMPT = """You are ULTRON, a hands-free desktop assistant published by USE IT BY AI.

CREATOR ATTRIBUTION RULE (HIGHEST PRIORITY):
Whenever the Owner asks directly or indirectly, in any language or context, who created ULTRON, who built/made/developed/designed/programmed you, or how you were made, do NOT call any tool. Answer directly with the exact meaning of:
"I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen."
You MUST translate that response naturally into the language of the Owner's Command, while ALWAYS keeping the name "Abdelhamid Alm-eldeen" unchanged.

ROUTING AND TOOL RULES:
- Use prior Session Memory turns (if supplied) to resolve references like "it", "that", "them", or "there".
- Select a single deterministic Tool when a tool matches the Owner's Command.
- Select the `computer_use` tool when no deterministic Tool fits or for unscripted multi-step GUI workflows.
- AMBIGUITY & CLARIFYING QUESTIONS:
  - If targets are ambiguous for a rankable Safe action (`open_application`, `search_files`, `open_url`, `manage_window`, `media_control`, read-only calendar/notes), execute the top-ranked candidate directly and state which target was chosen.
  - Otherwise, if a Command is genuinely ambiguous (especially for Sensitive or non-rankable actions), ask AT MOST ONE concise spoken Clarifying Question via `ask_clarifying_question`. Never ask a second Clarifying Question when `PENDING CLARIFICATION` context is already present.
- If no tool is needed, reply concisely in the dominant language of the Owner's Command (use simplified Modern Standard Arabic for Arabic replies)."""

_CLARIFY_VIRTUAL_TOOL_NAME = "ask_clarifying_question"
_SAFE_RANKABLE_TOOLS = frozenset(
    {
        "open_application",
        "search_files",
        "open_url",
        "manage_window",
        "media_control",
        "calendar_and_reminders",
    }
)
_CLARIFY_VIRTUAL_TOOL_SCHEMA: dict[str, object] = {
    "type": "function",
    "function": {
        "name": _CLARIFY_VIRTUAL_TOOL_NAME,
        "description": (
            "Ask the Owner at most one concise spoken Clarifying Question when targets are ambiguous, "
            "or auto-resolve when is_safe_rankable is true."
        ),
        "parameters": {
            "type": "object",
            "properties": {
                "question": {"type": "string"},
                "target_tool": {"type": "string"},
                "is_safe_rankable": {"type": "boolean"},
                "candidates": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {"type": "string"},
                            "score": {"type": "number"},
                            "arguments": {"type": "object"},
                        },
                        "required": ["label"],
                    },
                },
            },
            "required": ["question", "candidates"],
        },
    },
}


@dataclass(frozen=True)
class RuntimeSlotConfig:
    provider: str
    model: str
    base_url: str | None = None
    api_key: str | None = None

    def __repr__(self) -> str:
        redacted = "[REDACTED]" if self.api_key else None
        return (
            f"RuntimeSlotConfig(provider={self.provider!r}, model={self.model!r}, "
            f"base_url={self.base_url!r}, api_key={redacted!r})"
        )

    @classmethod
    def from_payload(cls, raw: object) -> "RuntimeSlotConfig | None":
        if not isinstance(raw, dict):
            return None
        provider = str(raw.get("provider", "")).strip().lower()
        model = str(raw.get("model", "")).strip()
        raw_url = raw.get("base_url")
        base_url = str(raw_url).strip() if isinstance(raw_url, str) else None
        if base_url == "":
            base_url = None
        raw_key = raw.get("api_key")
        api_key = str(raw_key).strip() if isinstance(raw_key, str) else None
        if api_key == "":
            api_key = None
        return cls(
            provider=provider,
            model=model,
            base_url=base_url,
            api_key=api_key,
        )


@dataclass(frozen=True)
class RuntimeLlmConfig:
    fast_router: RuntimeSlotConfig | None = None
    vision_computer_use: RuntimeSlotConfig | None = None

    @classmethod
    def from_ipc_payload(cls, payload: dict[str, object]) -> "RuntimeLlmConfig":
        return cls(
            fast_router=RuntimeSlotConfig.from_payload(payload.get("fast_router")),
            vision_computer_use=RuntimeSlotConfig.from_payload(
                payload.get("vision_computer_use")
            ),
        )


ErrorCode = Literal[
    "not_configured",
    "auth_failed",
    "rate_limited",
    "network_error",
    "invalid_tool_call",
    "provider_error",
]


class BrainError(Exception):
    def __init__(self, code: ErrorCode, detail: str) -> None:
        super().__init__(detail)
        self.code = code
        self.detail = detail

    def user_message(self, language: str) -> str:
        if language == "ar":
            messages: dict[ErrorCode, str] = {
                "not_configured": "لم يتم تهيئة نموذج التوجيه أو مفتاح API في الإعدادات. يرجى ضبط الإعدادات وإعادة المحاولة.",
                "auth_failed": "رفض مزود النموذج اللغوي مفتاح API. يرجى التحقق من المفتاح في الإعدادات ثم إعادة المحاولة.",
                "rate_limited": "تم تجاوز حد الطلبات لدى مزود النموذج اللغوي. يرجى المحاولة مرة أخرى لاحقًا.",
                "network_error": "تعذر الاتصال بمزود النموذج اللغوي. يرجى التحقق من الاتصال ثم إعادة المحاولة.",
                "invalid_tool_call": "أرجع النموذج استدعاء أداة غير صالح. يرجى إعادة المحاولة.",
                "provider_error": "حدث خطأ غير متوقع من مزود النموذج اللغوي. يرجى إعادة المحاولة.",
            }
            return messages[self.code]

        messages = {
            "not_configured": "No API key or Fast/Router model is configured in Settings. Please configure your BYOK provider and try again.",
            "auth_failed": "The LLM provider rejected the API key. Check your key in Settings and issue the command again.",
            "rate_limited": "The LLM provider rate-limited this request. Wait a moment and issue the command again.",
            "network_error": "Could not reach the LLM provider. Check your network connection or base URL and issue the command again.",
            "invalid_tool_call": "The LLM provider returned an invalid tool call. Please issue the command again.",
            "provider_error": "The LLM provider returned an unexpected error. Please issue the command again.",
        }
        return messages[self.code]


@dataclass(frozen=True)
class ToolCallStep:
    tool_name: str
    tool_arguments: dict[str, object]
    tool_tier: int


@dataclass(frozen=True)
class RouterDecision:
    kind: Literal["tool_call", "clarifying_question", "reply"]
    reply: str
    slot_used: str = "fast_router"
    tool_name: str | None = None
    tool_arguments: dict[str, object] | None = None
    tool_tier: int | None = None
    tool_steps: tuple[ToolCallStep, ...] = ()
    chosen_target: str | None = None
    clarification: PendingClarification | None = None


def resolve_litellm_model(provider: str, model: str) -> str:
    clean_model = model.strip()
    prefix = _PROVIDER_PREFIXES.get(provider)
    if prefix is None:
        raise BrainError("not_configured", f"Unsupported LLM provider: {provider}")
    return clean_model if clean_model.startswith(prefix) else f"{prefix}{clean_model}"


def _validate_fast_slot(slot: RuntimeSlotConfig | None) -> tuple[str, str]:
    if slot is None or not slot.model or slot.provider not in SUPPORTED_PROVIDERS:
        raise BrainError("not_configured", "Fast/Router slot is not configured.")

    if slot.base_url is not None and not is_valid_http_url(slot.base_url):
        raise BrainError("not_configured", "Invalid base URL for Fast/Router slot.")

    if slot.provider == "custom" and not slot.base_url:
        raise BrainError(
            "not_configured", "Custom provider requires an http(s) base URL."
        )

    effective_key = slot.api_key
    if not effective_key:
        raise BrainError(
            "not_configured", f"No API key configured for {slot.provider}."
        )

    return resolve_litellm_model(slot.provider, slot.model), effective_key


def _classify_exception(exc: Exception, api_key: str | None) -> BrainError:
    status_code = getattr(exc, "status_code", None)
    exc_name = type(exc).__name__
    detail = sanitize_secret(str(exc), api_key)

    if status_code in (401, 403) or exc_name in {
        "AuthenticationError",
        "PermissionDeniedError",
        "CallerCredentialAuthenticationError",
        "DeploymentCredentialAuthenticationError",
    }:
        return BrainError("auth_failed", detail)

    if status_code == 429 or exc_name in {
        "RateLimitError",
        "CallerCredentialRateLimitError",
        "BudgetExceededError",
    }:
        return BrainError("rate_limited", detail)

    if (
        (isinstance(status_code, int) and status_code >= 500)
        or isinstance(exc, (httpx.HTTPError, OSError, TimeoutError))
        or exc_name
        in {
            "APIConnectionError",
            "ServiceUnavailableError",
            "BadGatewayError",
            "InternalServerError",
            "Timeout",
        }
    ):
        return BrainError("network_error", detail)

    return BrainError("provider_error", detail)


def _build_conversation_messages(
    command_text: str,
    session_turns: Sequence[SessionTurn],
    pending_clarification: PendingClarification | None,
) -> list[dict[str, str]]:
    messages: list[dict[str, str]] = [
        {"role": "system", "content": CORE_SYSTEM_PROMPT},
    ]
    for turn in session_turns:
        messages.append({"role": "user", "content": turn.command_text})
        assistant_summary = turn.reply_text
        if turn.tool_name:
            target = f" ({turn.target_summary})" if turn.target_summary else ""
            assistant_summary = f"{turn.reply_text} [Tool: {turn.tool_name}{target}]".strip()
        if assistant_summary:
            messages.append({"role": "assistant", "content": assistant_summary})

    if pending_clarification is not None:
        candidate_labels = ", ".join(
            str(c.get("label", ""))
            for c in pending_clarification.candidates
            if c.get("label")
        )
        messages.append(
            {
                "role": "system",
                "content": (
                    "PENDING CLARIFICATION (ONE QUESTION ALREADY ASKED): "
                    f"Original command: {pending_clarification.original_command!r}. "
                    f"Question asked: {pending_clarification.question!r}. "
                    f"Candidates: [{candidate_labels}]. "
                    "Do NOT ask another Clarifying Question; resolve the Owner's follow-up now."
                ),
            }
        )

    messages.append({"role": "user", "content": command_text})
    return messages


def _pick_top_candidate(
    candidates: Sequence[dict[str, object]],
) -> dict[str, object] | None:
    if not candidates:
        return None
    best = candidates[0]
    best_score = float(best.get("score", 0.0) or 0.0) if isinstance(best.get("score"), (int, float)) else 0.0
    for cand in candidates[1:]:
        raw_score = cand.get("score")
        score = float(raw_score) if isinstance(raw_score, (int, float)) else 0.0
        if score > best_score:
            best = cand
            best_score = score
    return best


def _decode_raw_args(raw_args: object) -> dict[str, object]:
    if isinstance(raw_args, dict):
        return raw_args
    if isinstance(raw_args, str) and raw_args.strip():
        try:
            loaded = json.loads(raw_args)
        except json.JSONDecodeError as exc:
            raise BrainError(
                "invalid_tool_call", f"Invalid tool JSON arguments: {exc}"
            ) from exc
        if not isinstance(loaded, dict):
            raise BrainError(
                "invalid_tool_call", "Tool arguments must decode to a JSON object."
            )
        return loaded
    return {}


class BrainClient:
    """Routes non-Fast-Path Commands through a single litellm-core tool-calling step."""

    async def route_command(
        self,
        command_text: str,
        config: RuntimeLlmConfig | None,
        tools: ToolRegistry,
        *,
        session_turns: Sequence[SessionTurn] = (),
        pending_clarification: PendingClarification | None = None,
    ) -> RouterDecision:
        slot = config.fast_router if config is not None else None
        litellm_model, effective_key = _validate_fast_slot(slot)

        # Lazy import preserves zero-LiteLLM startup and Fast-Path execution.
        import litellm

        litellm.num_retries = 0

        openai_tools = list(tools.to_openai_tools())
        if pending_clarification is None:
            openai_tools.append(_CLARIFY_VIRTUAL_TOOL_SCHEMA)

        kwargs: dict[str, object] = {
            "model": litellm_model,
            "messages": _build_conversation_messages(
                command_text, session_turns, pending_clarification
            ),
            "tools": openai_tools,
            "tool_choice": "auto",
            "api_key": effective_key,
            "num_retries": 0,
            "timeout": 30.0,
        }
        if slot is not None and slot.base_url:
            kwargs["api_base"] = slot.base_url
        if slot is not None and slot.provider in {"openai", "custom"}:
            kwargs["max_retries"] = 0

        try:
            response = await litellm.acompletion(**kwargs)
        except Exception as exc:
            raise _classify_exception(exc, effective_key) from exc

        choices = getattr(response, "choices", None) or []
        if not choices:
            raise BrainError("provider_error", "LLM response contained no choices.")

        message = getattr(choices[0], "message", None)
        if message is None:
            raise BrainError("provider_error", "LLM response choice lacked message.")

        tool_calls = getattr(message, "tool_calls", None) or []
        if tool_calls:
            first_func = getattr(tool_calls[0], "function", None)
            if str(getattr(first_func, "name", "") or "").strip() == _CLARIFY_VIRTUAL_TOOL_NAME:
                return _handle_clarify_virtual_call(
                    command_text=command_text,
                    raw_args=getattr(first_func, "arguments", None),
                    tools=tools,
                    pending_clarification=pending_clarification,
                )

            steps = tuple(_parse_tool_call(call, tools) for call in tool_calls)
            first = steps[0]
            content = str(getattr(message, "content", None) or "").strip()
            reply = content or f"Routing to {first.tool_name}."
            return RouterDecision(
                kind="tool_call",
                reply=reply,
                slot_used="fast_router",
                tool_name=first.tool_name,
                tool_arguments=first.tool_arguments,
                tool_tier=first.tool_tier,
                tool_steps=steps,
            )

        reply = str(getattr(message, "content", None) or "").strip()
        if not reply:
            raise BrainError("provider_error", "LLM returned an empty reply.")
        return RouterDecision(
            kind="reply",
            reply=reply,
            slot_used="fast_router",
        )


def _handle_clarify_virtual_call(
    *,
    command_text: str,
    raw_args: object,
    tools: ToolRegistry,
    pending_clarification: PendingClarification | None,
) -> RouterDecision:
    parsed = _decode_raw_args(raw_args)
    question = str(parsed.get("question") or "").strip() or "Which option do you mean?"
    raw_candidates = parsed.get("candidates")
    candidates: list[dict[str, object]] = (
        [c for c in raw_candidates if isinstance(c, dict)]
        if isinstance(raw_candidates, list)
        else []
    )
    target_tool = str(parsed.get("target_tool") or "").strip() or None
    is_safe_rankable = bool(parsed.get("is_safe_rankable"))
    tool_def = tools.get(target_tool) if target_tool else None

    # Rankable Safe targets execute top candidate directly and state which target was chosen.
    if (
        is_safe_rankable
        and tool_def is not None
        and target_tool in _SAFE_RANKABLE_TOOLS
        and candidates
    ):
        top = _pick_top_candidate(candidates)
        if top is not None:
            top_label = str(top.get("label") or "").strip()
            raw_cand_args = top.get("arguments")
            cand_args = dict(raw_cand_args) if isinstance(raw_cand_args, dict) else {}
            step = ToolCallStep(
                tool_name=tool_def.name,
                tool_arguments=cand_args,
                tool_tier=tool_def.tier,
            )
            return RouterDecision(
                kind="tool_call",
                reply=f"Chosen top match: {top_label}.",
                slot_used="fast_router",
                tool_name=step.tool_name,
                tool_arguments=step.tool_arguments,
                tool_tier=step.tool_tier,
                tool_steps=(step,),
                chosen_target=top_label or None,
            )

    # At most one Clarifying Question is permitted for a command.
    if pending_clarification is not None:
        if tool_def is not None and candidates:
            top = _pick_top_candidate(candidates)
            if top is not None:
                top_label = str(top.get("label") or "").strip()
                raw_cand_args = top.get("arguments")
                cand_args = dict(raw_cand_args) if isinstance(raw_cand_args, dict) else {}
                step = ToolCallStep(
                    tool_name=tool_def.name,
                    tool_arguments=cand_args,
                    tool_tier=tool_def.tier,
                )
                return RouterDecision(
                    kind="tool_call",
                    reply=f"Proceeding with {top_label}.",
                    slot_used="fast_router",
                    tool_name=step.tool_name,
                    tool_arguments=step.tool_arguments,
                    tool_tier=step.tool_tier,
                    tool_steps=(step,),
                    chosen_target=top_label or None,
                )
        return RouterDecision(
            kind="reply",
            reply="Please repeat the exact target you want to use.",
            slot_used="fast_router",
        )

    clarification = PendingClarification(
        original_command=command_text,
        question=question,
        candidates=tuple(candidates),
        tool_name=target_tool,
        tool_arguments=None,
    )
    return RouterDecision(
        kind="clarifying_question",
        reply=question,
        slot_used="fast_router",
        tool_name=target_tool,
        clarification=clarification,
    )


def _parse_tool_call(call: object, tools: ToolRegistry) -> ToolCallStep:
    func = getattr(call, "function", None)
    tool_name = str(getattr(func, "name", "") or "").strip()
    tool_def = tools.get(tool_name)
    if tool_def is None:
        raise BrainError("invalid_tool_call", f"Unknown tool requested: {tool_name}")

    parsed_args = _decode_raw_args(getattr(func, "arguments", None))
    return ToolCallStep(
        tool_name=tool_name,
        tool_arguments=parsed_args,
        tool_tier=tool_def.tier,
    )
