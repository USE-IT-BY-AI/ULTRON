from __future__ import annotations

from dataclasses import dataclass
from typing import Literal

from app.memory.redaction import sanitize_audit_mapping, sanitize_audit_text

DEFAULT_SESSION_TIMEOUT_SECONDS = 300
DEFAULT_CLARIFICATION_TIMEOUT_SECONDS = 15.0
MIN_SESSION_TIMEOUT_SECONDS = 1
MAX_SESSION_TIMEOUT_SECONDS = 86_400
MAX_SESSION_TURNS = 12

VoiceprintStatus = Literal[
    "verified_standard",
    "verified_strict",
    "ptt_bypass",
    "failed",
    "unenrolled",
    "text_ipc",
    "unknown",
]

AuditOutcome = Literal[
    "success",
    "clarifying_question",
    "rejected",
    "timed_out",
    "category_locked",
    "aborted",
    "error",
]

AuditPurgeScope = Literal["all", "date_range"]


@dataclass(frozen=True)
class VoiceprintContext:
    status: str = "unknown"
    score: float | None = None

    def with_strict_upgrade(self, strict_confirmed: bool) -> "VoiceprintContext":
        if strict_confirmed:
            return VoiceprintContext(status="verified_strict", score=self.score)
        return self


@dataclass(frozen=True)
class AuditDateRange:
    start_at: str | None = None
    end_at: str | None = None


@dataclass(frozen=True)
class SessionTurn:
    cmd_id: str
    command_text: str
    reply_text: str
    tool_name: str | None = None
    target_summary: str | None = None
    created_at_ms: int = 0


@dataclass(frozen=True)
class ClarificationCandidate:
    label: str
    score: float = 0.0
    arguments: dict[str, object] | None = None

    @classmethod
    def from_raw(cls, raw: object) -> "ClarificationCandidate | None":
        if not isinstance(raw, dict):
            return None
        label = sanitize_audit_text(raw.get("label"))
        if not label:
            return None
        raw_score = raw.get("score")
        score = (
            float(raw_score)
            if isinstance(raw_score, (int, float)) and not isinstance(raw_score, bool)
            else 0.0
        )
        raw_args = raw.get("arguments")
        args = (
            sanitize_audit_mapping(dict(raw_args))
            if isinstance(raw_args, dict)
            else None
        )
        return cls(label=label, score=score, arguments=args)

    @classmethod
    def parse_list(cls, raw: object) -> tuple["ClarificationCandidate", ...]:
        if not isinstance(raw, list):
            return ()
        return tuple(c for item in raw if (c := cls.from_raw(item)) is not None)

    def to_dict(self) -> dict[str, object]:
        payload: dict[str, object] = {"label": self.label, "score": self.score}
        if self.arguments is not None:
            payload["arguments"] = sanitize_audit_mapping(self.arguments)
        return payload


@dataclass(frozen=True)
class PendingClarification:
    original_command: str
    question: str
    candidates: tuple[ClarificationCandidate, ...]
    tool_name: str | None = None
    tool_arguments: dict[str, object] | None = None
    language: str = "en"
    created_at_ms: int = 0


@dataclass(frozen=True)
class AuditLogEntry:
    id: int
    created_at: str
    created_at_ms: int
    cmd_id: str
    command_text: str
    voiceprint_status: str
    voiceprint_score: float | None
    handled_by: str
    action: str
    tool_tier: int | None
    tool_name: str | None
    action_summary: str | None
    outcome: str
    reply_text: str
    error_code: str | None

    def to_dict(self) -> dict[str, object]:
        return {
            "id": self.id,
            "created_at": self.created_at,
            "created_at_ms": self.created_at_ms,
            "cmd_id": self.cmd_id,
            "command_text": self.command_text,
            "voiceprint_status": self.voiceprint_status,
            "voiceprint_score": self.voiceprint_score,
            "handled_by": self.handled_by,
            "action": self.action,
            "tool_tier": self.tool_tier,
            "tool_name": self.tool_name,
            "action_summary": self.action_summary,
            "outcome": self.outcome,
            "reply_text": self.reply_text,
            "error_code": self.error_code,
        }


@dataclass(frozen=True)
class AuditQueryResult:
    entries: tuple[AuditLogEntry, ...]
    total_count: int

    def to_dict(self) -> dict[str, object]:
        return {
            "entries": [entry.to_dict() for entry in self.entries],
            "total_count": self.total_count,
        }
