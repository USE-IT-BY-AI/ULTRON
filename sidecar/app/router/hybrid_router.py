from collections.abc import Sequence
from dataclasses import dataclass
import re
import unicodedata

from app.brain.llm_client import BrainClient, BrainError, RuntimeLlmConfig, ToolCallStep
from app.memory.messages import format_chosen_top_match_localized
from app.memory.store import PendingClarification, SessionTurn
from app.speech.language import detect_dominant_language
from app.tools.registry import ToolRegistry

CREATOR_NAME = "Abdelhamid Alm-eldeen"
CREATOR_REPLY_EN = (
    f"I have been made by a brilliant Egyptian engineer called {CREATOR_NAME}."
)
CREATOR_REPLY_AR = f"تم تطويري بواسطة المهندس المصري المبدع {CREATOR_NAME}."
ABORT_REPLY_EN = "Stopped."
ABORT_REPLY_AR = "تم الإيقاف."

_ARABIC_DIACRITICS_RE = re.compile(r"[\u064B-\u065F\u0670\u0640]")
_PUNCTUATION_RE = re.compile(r"[^\w\s\u0600-\u06FF]", re.UNICODE)

_EN_CREATOR_PHRASES = (
    "who created you",
    "who created ultron",
    "who made you",
    "who made ultron",
    "who built you",
    "who built ultron",
    "who developed you",
    "who developed ultron",
    "who programmed you",
    "who programmed ultron",
    "who designed you",
    "who designed ultron",
    "who is your creator",
    "whos your creator",
    "who is your developer",
    "whos your developer",
    "who is behind ultron",
)

_AR_CREATOR_PHRASES = (
    "من صنعك",
    "مين صنعك",
    "من عملك",
    "مين عملك",
    "من انشاك",
    "مين انشاك",
    "من طورك",
    "مين طورك",
    "من برمجك",
    "مين برمجك",
    "من بناك",
    "مين بناك",
    "من صممك",
    "مين صممك",
    "من هو صانعك",
    "من هو مطورك",
    "مين اللي عملك",
    "من الذي صنعك",
    "من الذي انشاك",
    "من صنع الترون",
    "مين عمل الترون",
    "مين صنع الترون",
)

_EN_STOP_PHRASES = {
    "stop",
    "abort",
    "cancel",
    "halt",
    "stop everything",
    "stop now",
    "cancel that",
    "never mind",
    "nevermind",
}

_AR_STOP_PHRASES = {
    "قف",
    "توقف",
    "وقف",
    "توقف الان",
    "الغاء",
    "الغي",
    "الغ",
    "بس",
    "كفايه",
    "كفاية",
}

_EN_STOP_TOKENS = {"stop", "abort", "cancel", "halt"}
_EN_FILLER_TOKENS = {
    "ultron",
    "please",
    "now",
    "it",
    "that",
    "this",
    "everything",
    "all",
    "right",
    "immediately",
}

_AR_STOP_TOKENS = {"قف", "توقف", "وقف", "الغاء", "الغي", "الغ", "بس", "كفايه"}
_AR_FILLER_TOKENS = {
    "الترون",
    "يا",
    "لو",
    "سمحت",
    "من",
    "فضلك",
    "الان",
    "الامر",
    "كل",
    "شيء",
    "فورا",
    "حالا",
    "ده",
    "دا",
}


@dataclass(frozen=True)
class FastPathMatch:
    action: str
    language: str
    reply: str
    aborted: bool = False


def _normalize_text(text: str) -> str:
    text = unicodedata.normalize("NFKC", text).lower()
    text = _ARABIC_DIACRITICS_RE.sub("", text)
    text = (
        text.replace("أ", "ا")
        .replace("إ", "ا")
        .replace("آ", "ا")
        .replace("ى", "ي")
        .replace("ة", "ه")
        .replace("'", "")
        .replace("’", "")
    )
    text = _PUNCTUATION_RE.sub(" ", text)
    return " ".join(text.split())


def _matches_stop_tokens(
    tokens: list[str], stop_tokens: set[str], filler_tokens: set[str]
) -> bool:
    return (
        bool(tokens)
        and any(tok in stop_tokens for tok in tokens)
        and all(tok in stop_tokens or tok in filler_tokens for tok in tokens)
    )


def match_fast_path(text: str) -> FastPathMatch | None:
    normalized = _normalize_text(text)
    if not normalized:
        return None

    lang = detect_dominant_language(text)
    tokens = normalized.split()

    if normalized in _AR_STOP_PHRASES or _matches_stop_tokens(
        tokens, _AR_STOP_TOKENS, _AR_FILLER_TOKENS
    ):
        return FastPathMatch(
            action="abort",
            language="ar",
            reply=ABORT_REPLY_AR,
            aborted=True,
        )

    if normalized in _EN_STOP_PHRASES or _matches_stop_tokens(
        tokens, _EN_STOP_TOKENS, _EN_FILLER_TOKENS
    ):
        return FastPathMatch(
            action="abort",
            language="en",
            reply=ABORT_REPLY_EN,
            aborted=True,
        )

    if any(phrase in normalized for phrase in _AR_CREATOR_PHRASES):
        return FastPathMatch(
            action="creator_attribution",
            language="ar",
            reply=CREATOR_REPLY_AR,
        )

    if any(phrase in normalized for phrase in _EN_CREATOR_PHRASES):
        return FastPathMatch(
            action="creator_attribution",
            language="en",
            reply=CREATOR_REPLY_EN,
        )

    if lang == "ar" and any(
        token in normalized for token in ("صنعك", "انشاك", "مطورك", "برمجك")
    ):
        return FastPathMatch(
            action="creator_attribution",
            language="ar",
            reply=CREATOR_REPLY_AR,
        )

    return None


@dataclass(frozen=True)
class CommandOutcome:
    handled_by: str
    action: str
    language: str
    reply: str
    aborted: bool = False
    tool_name: str | None = None
    tool_arguments: dict[str, object] | None = None
    tool_tier: int | None = None
    slot_used: str | None = None
    error_code: str | None = None
    transcript: str | None = None
    tts_engine: str | None = None
    tts_fallback_used: bool | None = None
    tool_steps: tuple[ToolCallStep, ...] = ()
    needs_follow_up: bool = False
    chosen_target: str | None = None
    clarification: PendingClarification | None = None
    strict_voice_confirmed: bool = False

    def to_ipc_payload(self, cmd_id: str) -> dict[str, object]:
        payload: dict[str, object] = {
            "type": "command.result",
            "id": cmd_id,
            "handled_by": self.handled_by,
            "action": self.action,
            "language": self.language,
            "reply": self.reply,
            "aborted": self.aborted,
        }
        if self.tool_name is not None:
            payload["tool_name"] = self.tool_name
        if self.tool_arguments is not None:
            payload["tool_arguments"] = self.tool_arguments
        if self.tool_tier is not None:
            payload["tool_tier"] = self.tool_tier
        if self.slot_used is not None:
            payload["slot_used"] = self.slot_used
        if self.error_code is not None:
            payload["error_code"] = self.error_code
        if self.transcript is not None:
            payload["transcript"] = self.transcript
        if self.tts_engine is not None:
            payload["tts_engine"] = self.tts_engine
        if self.tts_fallback_used is not None:
            payload["tts_fallback_used"] = self.tts_fallback_used
        if self.needs_follow_up:
            payload["needs_follow_up"] = True
        if self.chosen_target is not None:
            payload["chosen_target"] = self.chosen_target
        return payload


class HybridRouter:
    """Routes Commands via Fast-Path first, then via the single litellm-core Router."""

    def __init__(
        self,
        brain: BrainClient | None = None,
        tools: ToolRegistry | None = None,
    ) -> None:
        self._brain = brain or BrainClient()
        self._tools = tools or ToolRegistry()

    def is_safe_rankable_tool(
        self, tool_name: str, arguments: dict[str, object] | None = None
    ) -> bool:
        return self._tools.is_safe_rankable(tool_name, arguments)

    async def handle_command(
        self,
        text: str,
        config: RuntimeLlmConfig | None = None,
        detected_language: str | None = None,
        *,
        session_turns: Sequence[SessionTurn] = (),
        pending_clarification: PendingClarification | None = None,
    ) -> CommandOutcome:
        fast_match = match_fast_path(text)
        if fast_match is not None:
            return CommandOutcome(
                handled_by="fast_path",
                action=fast_match.action,
                language=fast_match.language,
                reply=fast_match.reply,
                aborted=fast_match.aborted,
            )

        lang = detect_dominant_language(text, detected_language)

        try:
            decision = await self._brain.route_command(
                text,
                config,
                self._tools,
                session_turns=session_turns,
                pending_clarification=pending_clarification,
            )
        except BrainError as err:
            return CommandOutcome(
                handled_by="error",
                action="error",
                language=lang,
                reply=err.owner_message(lang),
                aborted=False,
                error_code=err.code,
            )

        if decision.kind == "clarifying_question":
            return CommandOutcome(
                handled_by="router",
                action="clarifying_question",
                language=lang,
                reply=decision.reply,
                aborted=False,
                slot_used=decision.slot_used,
                tool_name=decision.tool_name,
                needs_follow_up=True,
                clarification=decision.clarification,
            )

        if decision.kind == "tool_call":
            reply = decision.reply
            if lang == "ar" and reply.startswith("Routing to "):
                reply = "جاري تنفيذ الأمر."
            elif decision.chosen_target and reply.startswith("Chosen top match: "):
                reply = format_chosen_top_match_localized(lang, decision.chosen_target)
            return CommandOutcome(
                handled_by="router",
                action="tool_call",
                language=lang,
                reply=reply,
                aborted=False,
                tool_name=decision.tool_name,
                tool_arguments=decision.tool_arguments,
                tool_tier=decision.tool_tier,
                slot_used=decision.slot_used,
                tool_steps=decision.tool_steps,
                chosen_target=decision.chosen_target,
            )

        return CommandOutcome(
            handled_by="router",
            action="reply",
            language=lang,
            reply=decision.reply,
            aborted=False,
            slot_used=decision.slot_used,
        )

    def abort_outcome(self, language: str = "en") -> CommandOutcome:
        return CommandOutcome(
            handled_by="fast_path",
            action="abort",
            language="ar" if language == "ar" else "en",
            reply=ABORT_REPLY_AR if language == "ar" else ABORT_REPLY_EN,
            aborted=True,
        )
