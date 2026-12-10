from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import sqlite3
import threading
import time
from typing import Literal

DEFAULT_SESSION_TIMEOUT_SECONDS = 300
MAX_SESSION_TURNS = 12
_DEFAULT_SESSION_KEY = "default"
_MIN_BASE64_BLOB_CHARS = 64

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

_SENSITIVE_FIELD_RE = re.compile(
    r"(?i)(?:[\"']?(?:api[_-]?key|password|passwd|secret|token|authorization|"
    r"audio_base64|screenshot_base64|image_base64|screenshot|raw_audio)[\"']?"
    r"\s*[:=]\s*)"
    r"(?:\"[^\"]*\"|'[^']*'|[^\s,;}\]]+)"
)
_BEARER_RE = re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._\-+/=]{8,}")
_KNOWN_KEY_PREFIX_RE = re.compile(
    r"\b(?:sk-(?:ant-|or-v1-|proj-)?[A-Za-z0-9_\-]{8,}|gsk_[A-Za-z0-9_\-]{8,}|"
    r"AIza[A-Za-z0-9_\-]{12,})\b"
)
_DATA_URI_BINARY_RE = re.compile(
    r"(?i)data:(?:audio|image|video|application/octet-stream)/[^;\s]+;base64,[A-Za-z0-9+/=]{16,}"
)
_LONG_BASE64_RE = re.compile(
    rf"(?<![A-Za-z0-9_\-])[A-Za-z0-9+/]{{{_MIN_BASE64_BLOB_CHARS},}}={{0,2}}(?![A-Za-z0-9_\-])"
)


def default_memory_db_path() -> Path:
    configured = os.environ.get("ULTRON_MEMORY_DB_PATH", "").strip()
    if configured:
        return Path(configured)
    return Path.home() / ".local" / "share" / "ultron" / "ultron_memory.db"


def _default_clock_ms() -> int:
    return int(time.time() * 1000)


def _format_iso_utc(epoch_ms: int) -> str:
    dt = datetime.fromtimestamp(epoch_ms / 1000.0, tz=timezone.utc)
    return dt.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def parse_iso_timestamp_ms(raw: str, *, end_of_day_if_date: bool = False) -> int:
    clean = raw.strip()
    if not clean:
        raise ValueError("Timestamp cannot be empty.")
    if len(clean) == 10 and clean[4] == "-" and clean[7] == "-":
        suffix = "T23:59:59.999+00:00" if end_of_day_if_date else "T00:00:00.000+00:00"
        clean = f"{clean}{suffix}"
    elif clean.endswith("Z"):
        clean = f"{clean[:-1]}+00:00"
    dt = datetime.fromisoformat(clean)
    if dt.tzinfo is None:
        dt = dt.replace(tzinfo=timezone.utc)
    return int(dt.timestamp() * 1000)


def sanitize_audit_text(value: object) -> str:
    """Convert to clean UTF-8 text and strip secrets, passwords, keys, audio, or images."""
    if value is None:
        return ""
    if isinstance(value, (bytes, bytearray, memoryview)):
        return "[BINARY_OMITTED]"
    text = str(value)
    if not text:
        return ""
    text = _DATA_URI_BINARY_RE.sub("[BINARY_OMITTED]", text)
    text = _SENSITIVE_FIELD_RE.sub(
        lambda m: f"{m.group(0).split(':', 1)[0].split('=', 1)[0]}=[REDACTED]",
        text,
    )
    text = _BEARER_RE.sub("Bearer [REDACTED]", text)
    text = _KNOWN_KEY_PREFIX_RE.sub("[REDACTED_KEY]", text)
    text = _LONG_BASE64_RE.sub("[BINARY_OMITTED]", text)
    return text.strip()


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
        label = str(raw.get("label") or "").strip()
        if not label:
            return None
        raw_score = raw.get("score")
        score = (
            float(raw_score)
            if isinstance(raw_score, (int, float)) and not isinstance(raw_score, bool)
            else 0.0
        )
        raw_args = raw.get("arguments")
        args = dict(raw_args) if isinstance(raw_args, dict) else None
        return cls(label=label, score=score, arguments=args)

    @classmethod
    def parse_list(cls, raw: object) -> tuple["ClarificationCandidate", ...]:
        if not isinstance(raw, list):
            return ()
        return tuple(c for item in raw if (c := cls.from_raw(item)) is not None)

    def to_dict(self) -> dict[str, object]:
        payload: dict[str, object] = {"label": self.label, "score": self.score}
        if self.arguments is not None:
            payload["arguments"] = self.arguments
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

    @classmethod
    def parse_list(cls, raw: object) -> tuple["ClarificationCandidate", ...]:
        if not isinstance(raw, list):
            return ()
        return tuple(c for item in raw if (c := cls.from_raw(item)) is not None)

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

    @classmethod
    def parse_list(cls, raw: object) -> tuple["ClarificationCandidate", ...]:
        if not isinstance(raw, list):
            return ()
        return tuple(c for item in raw if (c := cls.from_raw(item)) is not None)

    def to_dict(self) -> dict[str, object]:
        return {
            "entries": [entry.to_dict() for entry in self.entries],
            "total_count": self.total_count,
        }


class MemoryStore:
    """SQLite store for short-lived Session Memory and append-only Audit Log."""

    def __init__(
        self,
        db_path: Path | str | None = None,
        *,
        clock_ms: Callable[[], int] = _default_clock_ms,
    ) -> None:
        self._db_path = Path(db_path) if db_path is not None else default_memory_db_path()
        self._clock_ms = clock_ms
        self._lock = threading.Lock()
        self._ensure_schema()

    @property
    def db_path(self) -> Path:
        return self._db_path

    def _connect(self) -> sqlite3.Connection:
        self._db_path.parent.mkdir(parents=True, exist_ok=True)
        conn = sqlite3.connect(self._db_path, timeout=15.0)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA busy_timeout=15000")
        conn.execute("PRAGMA synchronous=NORMAL")
        return conn

    def _ensure_schema(self) -> None:
        with self._lock, self._connect() as conn:
            mode_row = conn.execute("PRAGMA journal_mode").fetchone()
            if mode_row is None or str(mode_row[0]).lower() != "wal":
                conn.execute("PRAGMA journal_mode=WAL")
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS session_state (
                    session_key TEXT PRIMARY KEY,
                    last_activity_ms INTEGER NOT NULL,
                    pending_clarification_json TEXT
                );

                CREATE TABLE IF NOT EXISTS session_turns (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_key TEXT NOT NULL,
                    cmd_id TEXT NOT NULL,
                    command_text TEXT NOT NULL,
                    reply_text TEXT NOT NULL,
                    tool_name TEXT,
                    target_summary TEXT,
                    created_at_ms INTEGER NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_session_turns_key_id
                    ON session_turns (session_key, id);

                CREATE TABLE IF NOT EXISTS audit_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    created_at TEXT NOT NULL,
                    created_at_ms INTEGER NOT NULL,
                    cmd_id TEXT NOT NULL,
                    command_text TEXT NOT NULL,
                    voiceprint_status TEXT NOT NULL,
                    voiceprint_score REAL,
                    handled_by TEXT NOT NULL,
                    action TEXT NOT NULL,
                    tool_tier INTEGER,
                    tool_name TEXT,
                    action_summary TEXT,
                    outcome TEXT NOT NULL,
                    reply_text TEXT NOT NULL,
                    error_code TEXT
                );

                CREATE INDEX IF NOT EXISTS idx_audit_log_created_at_ms
                    ON audit_log (created_at_ms DESC, id DESC);

                CREATE TABLE IF NOT EXISTS _audit_internal_guard (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                INSERT OR IGNORE INTO _audit_internal_guard (key, value)
                VALUES ('owner_purge_active', '0');

                CREATE TRIGGER IF NOT EXISTS audit_log_no_update
                BEFORE UPDATE ON audit_log
                BEGIN
                    SELECT RAISE(ABORT, 'audit_log is append-only and cannot be edited');
                END;

                CREATE TRIGGER IF NOT EXISTS audit_log_no_delete
                BEFORE DELETE ON audit_log
                WHEN COALESCE(
                    (SELECT value FROM _audit_internal_guard WHERE key = 'owner_purge_active'),
                    '0'
                ) != '1'
                BEGIN
                    SELECT RAISE(ABORT, 'audit_log is append-only; only Owner purge may delete rows');
                END;
                """
            )
            conn.commit()

    def _expire_if_idle_conn(
        self,
        conn: sqlite3.Connection,
        *,
        idle_timeout_seconds: float,
        now_ms: int,
    ) -> bool:
        row = conn.execute(
            "SELECT last_activity_ms FROM session_state WHERE session_key = ?",
            (_DEFAULT_SESSION_KEY,),
        ).fetchone()
        if row is None:
            return False
        timeout_ms = max(0, int(idle_timeout_seconds * 1000))
        elapsed_ms = now_ms - int(row["last_activity_ms"])
        if timeout_ms == 0 or elapsed_ms > timeout_ms:
            conn.execute(
                "DELETE FROM session_turns WHERE session_key = ?",
                (_DEFAULT_SESSION_KEY,),
            )
            conn.execute(
                "DELETE FROM session_state WHERE session_key = ?",
                (_DEFAULT_SESSION_KEY,),
            )
            return True
        return False

    def load_active_session_turns(
        self,
        *,
        idle_timeout_seconds: float = DEFAULT_SESSION_TIMEOUT_SECONDS,
    ) -> list[SessionTurn]:
        now_ms = self._clock_ms()
        with self._lock, self._connect() as conn:
            expired = self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            )
            if expired:
                conn.commit()
                return []
            rows = conn.execute(
                """
                SELECT cmd_id, command_text, reply_text, tool_name, target_summary, created_at_ms
                FROM session_turns
                WHERE session_key = ?
                ORDER BY id DESC
                LIMIT ?
                """,
                (_DEFAULT_SESSION_KEY, MAX_SESSION_TURNS),
            ).fetchall()
        return [
            SessionTurn(
                cmd_id=str(row["cmd_id"]),
                command_text=str(row["command_text"]),
                reply_text=str(row["reply_text"]),
                tool_name=row["tool_name"],
                target_summary=row["target_summary"],
                created_at_ms=int(row["created_at_ms"]),
            )
            for row in reversed(rows)
        ]

    def append_session_turn(
        self,
        *,
        cmd_id: str,
        command_text: str,
        reply_text: str,
        tool_name: str | None = None,
        target_summary: str | None = None,
        idle_timeout_seconds: float = DEFAULT_SESSION_TIMEOUT_SECONDS,
    ) -> None:
        now_ms = self._clock_ms()
        clean_cmd = sanitize_audit_text(command_text)
        clean_reply = sanitize_audit_text(reply_text)
        clean_target = sanitize_audit_text(target_summary) if target_summary else None
        with self._lock, self._connect() as conn:
            self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            )
            conn.execute(
                """
                INSERT INTO session_turns (
                    session_key, cmd_id, command_text, reply_text, tool_name, target_summary, created_at_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    _DEFAULT_SESSION_KEY,
                    cmd_id,
                    clean_cmd,
                    clean_reply,
                    tool_name,
                    clean_target,
                    now_ms,
                ),
            )
            conn.execute(
                """
                DELETE FROM session_turns
                WHERE session_key = ?
                  AND id NOT IN (
                      SELECT id FROM session_turns
                      WHERE session_key = ?
                      ORDER BY id DESC
                      LIMIT ?
                  )
                """,
                (_DEFAULT_SESSION_KEY, _DEFAULT_SESSION_KEY, MAX_SESSION_TURNS),
            )
            conn.execute(
                """
                INSERT INTO session_state (session_key, last_activity_ms, pending_clarification_json)
                VALUES (?, ?, NULL)
                ON CONFLICT(session_key) DO UPDATE SET last_activity_ms = excluded.last_activity_ms
                """,
                (_DEFAULT_SESSION_KEY, now_ms),
            )
            conn.commit()

    def set_pending_clarification(
        self,
        clarification: PendingClarification | None,
        *,
        idle_timeout_seconds: float = DEFAULT_SESSION_TIMEOUT_SECONDS,
    ) -> None:
        now_ms = self._clock_ms()
        serialized = (
            json.dumps(
                {
                    "original_command": sanitize_audit_text(clarification.original_command),
                    "question": sanitize_audit_text(clarification.question),
                    "candidates": [c.to_dict() for c in clarification.candidates],
                    "tool_name": clarification.tool_name,
                    "tool_arguments": clarification.tool_arguments,
                    "language": clarification.language,
                    "created_at_ms": clarification.created_at_ms or now_ms,
                }
            )
            if clarification is not None
            else None
        )
        with self._lock, self._connect() as conn:
            self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            )
            conn.execute(
                """
                INSERT INTO session_state (session_key, last_activity_ms, pending_clarification_json)
                VALUES (?, ?, ?)
                ON CONFLICT(session_key) DO UPDATE SET
                    last_activity_ms = excluded.last_activity_ms,
                    pending_clarification_json = excluded.pending_clarification_json
                """,
                (_DEFAULT_SESSION_KEY, now_ms, serialized),
            )
            conn.commit()

    def get_active_clarification(
        self,
        *,
        idle_timeout_seconds: float = DEFAULT_SESSION_TIMEOUT_SECONDS,
    ) -> PendingClarification | None:
        now_ms = self._clock_ms()
        with self._lock, self._connect() as conn:
            expired = self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            )
            if expired:
                conn.commit()
                return None
            row = conn.execute(
                "SELECT pending_clarification_json FROM session_state WHERE session_key = ?",
                (_DEFAULT_SESSION_KEY,),
            ).fetchone()
        if row is None or not row["pending_clarification_json"]:
            return None
        parsed = json.loads(str(row["pending_clarification_json"]))
        cands = ClarificationCandidate.parse_list(parsed.get("candidates"))
        return PendingClarification(
            original_command=str(parsed.get("original_command", "")),
            question=str(parsed.get("question", "")),
            candidates=cands,
            tool_name=parsed.get("tool_name"),
            tool_arguments=parsed.get("tool_arguments"),
            language=str(parsed.get("language", "en")),
            created_at_ms=int(parsed.get("created_at_ms", 0)),
        )

    def clear_session_memory(self) -> None:
        with self._lock, self._connect() as conn:
            conn.execute("DELETE FROM session_turns WHERE session_key = ?", (_DEFAULT_SESSION_KEY,))
            conn.execute("DELETE FROM session_state WHERE session_key = ?", (_DEFAULT_SESSION_KEY,))
            conn.commit()

    def append_audit_entry(
        self,
        *,
        cmd_id: str,
        command_text: str,
        voiceprint_status: str = "text_ipc",
        voiceprint_score: float | None = None,
        handled_by: str,
        action: str,
        tool_tier: int | None = None,
        tool_name: str | None = None,
        action_summary: str | None = None,
        outcome: str = "success",
        reply_text: str = "",
        error_code: str | None = None,
    ) -> AuditLogEntry:
        now_ms = self._clock_ms()
        created_at = _format_iso_utc(now_ms)
        clean_cmd = sanitize_audit_text(command_text)
        clean_summary = sanitize_audit_text(action_summary) if action_summary else None
        clean_reply = sanitize_audit_text(reply_text)
        clean_status = sanitize_audit_text(voiceprint_status) or "unknown"
        with self._lock, self._connect() as conn:
            cur = conn.execute(
                """
                INSERT INTO audit_log (
                    created_at,
                    created_at_ms,
                    cmd_id,
                    command_text,
                    voiceprint_status,
                    voiceprint_score,
                    handled_by,
                    action,
                    tool_tier,
                    tool_name,
                    action_summary,
                    outcome,
                    reply_text,
                    error_code
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    created_at,
                    now_ms,
                    sanitize_audit_text(cmd_id),
                    clean_cmd,
                    clean_status,
                    voiceprint_score,
                    sanitize_audit_text(handled_by),
                    sanitize_audit_text(action),
                    tool_tier,
                    sanitize_audit_text(tool_name) if tool_name else None,
                    clean_summary,
                    sanitize_audit_text(outcome),
                    clean_reply,
                    sanitize_audit_text(error_code) if error_code else None,
                ),
            )
            row_id = int(cur.lastrowid)
            conn.commit()
        return AuditLogEntry(
            id=row_id,
            created_at=created_at,
            created_at_ms=now_ms,
            cmd_id=sanitize_audit_text(cmd_id),
            command_text=clean_cmd,
            voiceprint_status=clean_status,
            voiceprint_score=voiceprint_score,
            handled_by=sanitize_audit_text(handled_by),
            action=sanitize_audit_text(action),
            tool_tier=tool_tier,
            tool_name=sanitize_audit_text(tool_name) if tool_name else None,
            action_summary=clean_summary,
            outcome=sanitize_audit_text(outcome),
            reply_text=clean_reply,
            error_code=sanitize_audit_text(error_code) if error_code else None,
        )

    @staticmethod
    def _append_date_range_clauses(
        clauses: list[str],
        params: list[object],
        start_at: str | None,
        end_at: str | None,
    ) -> None:
        if start_at and start_at.strip():
            clauses.append("created_at_ms >= ?")
            params.append(parse_iso_timestamp_ms(start_at, end_of_day_if_date=False))
        if end_at and end_at.strip():
            clauses.append("created_at_ms <= ?")
            params.append(parse_iso_timestamp_ms(end_at, end_of_day_if_date=True))

    def query_audit_entries(
        self,
        *,
        search: str | None = None,
        outcome: str | None = None,
        voiceprint_status: str | None = None,
        tool_name: str | None = None,
        start_at: str | None = None,
        end_at: str | None = None,
        limit: int = 100,
        offset: int = 0,
    ) -> AuditQueryResult:
        clauses: list[str] = []
        params: list[object] = []

        if search and search.strip():
            like = f"%{search.strip()}%"
            clauses.append(
                "(command_text LIKE ? OR reply_text LIKE ? OR COALESCE(tool_name, '') LIKE ? "
                "OR COALESCE(action_summary, '') LIKE ? OR action LIKE ?)"
            )
            params.extend([like, like, like, like, like])
        if outcome and outcome.strip():
            clauses.append("outcome = ?")
            params.append(outcome.strip())
        if voiceprint_status and voiceprint_status.strip():
            clauses.append("voiceprint_status = ?")
            params.append(voiceprint_status.strip())
        if tool_name and tool_name.strip():
            clauses.append("tool_name = ?")
            params.append(tool_name.strip())
        self._append_date_range_clauses(clauses, params, start_at, end_at)

        where_sql = f"WHERE {' AND '.join(clauses)}" if clauses else ""
        clamped_limit = max(1, min(limit, 500))
        clamped_offset = max(0, offset)

        with self._lock, self._connect() as conn:
            total_count = int(
                conn.execute(
                    f"SELECT COUNT(*) FROM audit_log {where_sql}",
                    params,
                ).fetchone()[0]
            )
            rows = conn.execute(
                f"""
                SELECT id, created_at, created_at_ms, cmd_id, command_text,
                       voiceprint_status, voiceprint_score, handled_by, action,
                       tool_tier, tool_name, action_summary, outcome, reply_text, error_code
                FROM audit_log
                {where_sql}
                ORDER BY created_at_ms DESC, id DESC
                LIMIT ? OFFSET ?
                """,
                [*params, clamped_limit, clamped_offset],
            ).fetchall()

        entries = tuple(
            AuditLogEntry(
                id=int(row["id"]),
                created_at=str(row["created_at"]),
                created_at_ms=int(row["created_at_ms"]),
                cmd_id=str(row["cmd_id"]),
                command_text=str(row["command_text"]),
                voiceprint_status=str(row["voiceprint_status"]),
                voiceprint_score=(
                    float(row["voiceprint_score"])
                    if row["voiceprint_score"] is not None
                    else None
                ),
                handled_by=str(row["handled_by"]),
                action=str(row["action"]),
                tool_tier=(
                    int(row["tool_tier"]) if row["tool_tier"] is not None else None
                ),
                tool_name=row["tool_name"],
                action_summary=row["action_summary"],
                outcome=str(row["outcome"]),
                reply_text=str(row["reply_text"]),
                error_code=row["error_code"],
            )
            for row in rows
        )
        return AuditQueryResult(entries=entries, total_count=total_count)

    def purge_audit_entries(
        self,
        *,
        scope: AuditPurgeScope,
        start_at: str | None = None,
        end_at: str | None = None,
    ) -> int:
        if scope == "all":
            where_sql = ""
            params: list[object] = []
        elif scope == "date_range":
            clauses: list[str] = []
            params = []
            self._append_date_range_clauses(clauses, params, start_at, end_at)
            if not clauses:
                raise ValueError(
                    "Date-range purge requires at least start_at or end_at."
                )
            where_sql = f"WHERE {' AND '.join(clauses)}"
        else:
            raise ValueError(f"Unsupported purge scope: {scope}")

        with self._lock, self._connect() as conn:
            conn.execute("BEGIN IMMEDIATE")
            try:
                conn.execute(
                    "UPDATE _audit_internal_guard SET value = '1' WHERE key = 'owner_purge_active'"
                )
                cur = conn.execute(f"DELETE FROM audit_log {where_sql}", params)
                deleted = int(cur.rowcount)
                conn.execute(
                    "UPDATE _audit_internal_guard SET value = '0' WHERE key = 'owner_purge_active'"
                )
                conn.commit()
                return deleted
            except Exception:
                conn.rollback()
                raise
