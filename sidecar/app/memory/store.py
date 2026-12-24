from __future__ import annotations

from collections.abc import Callable, Iterator
from contextlib import contextmanager
import json
import os
from pathlib import Path
import sqlite3
import threading
import time

from app.memory.models import (
    DEFAULT_CLARIFICATION_TIMEOUT_SECONDS,
    DEFAULT_SESSION_TIMEOUT_SECONDS,
    MAX_SESSION_TIMEOUT_SECONDS,
    MAX_SESSION_TURNS,
    MIN_SESSION_TIMEOUT_SECONDS,
    AuditDateRange,
    AuditLogEntry,
    AuditOutcome,
    AuditPurgeScope,
    AuditQueryResult,
    ClarificationCandidate,
    PendingClarification,
    SessionTurn,
    VoiceprintContext,
    VoiceprintStatus,
)
from app.memory.redaction import (
    format_iso_utc,
    parse_iso_timestamp_ms,
    sanitize_audit_mapping,
    sanitize_audit_text,
)

__all__ = [
    "DEFAULT_CLARIFICATION_TIMEOUT_SECONDS",
    "DEFAULT_SESSION_TIMEOUT_SECONDS",
    "MAX_SESSION_TIMEOUT_SECONDS",
    "MAX_SESSION_TURNS",
    "MIN_SESSION_TIMEOUT_SECONDS",
    "MEMORY_RUNTIME",
    "AuditDateRange",
    "AuditLogEntry",
    "AuditOutcome",
    "AuditPurgeScope",
    "AuditQueryResult",
    "ClarificationCandidate",
    "MemoryRuntimeRegistry",
    "MemoryStore",
    "PendingClarification",
    "SessionTurn",
    "VoiceprintContext",
    "VoiceprintStatus",
    "default_memory_db_path",
    "parse_iso_timestamp_ms",
    "sanitize_audit_mapping",
    "sanitize_audit_text",
]

_DEFAULT_SESSION_KEY = "default"


def default_memory_db_path() -> Path:
    configured = os.environ.get("ULTRON_MEMORY_DB_PATH", "").strip()
    if configured:
        return Path(configured)
    return Path.home() / ".local" / "share" / "ultron" / "ultron_memory.db"


def _default_clock_ms() -> int:
    return int(time.time() * 1000)


def _validate_positive_timeout_ms(idle_timeout_seconds: float) -> int:
    if idle_timeout_seconds <= 0 or idle_timeout_seconds > MAX_SESSION_TIMEOUT_SECONDS:
        raise ValueError(
            f"idle_timeout_seconds must be > 0 and <= {MAX_SESSION_TIMEOUT_SECONDS}."
        )
    return max(1, int(idle_timeout_seconds * 1000))


def _enforce_private_permissions(db_path: Path, *, chmod_parent: bool = False) -> None:
    if os.name != "posix":
        return
    if chmod_parent and db_path.parent.exists() and not db_path.parent.is_symlink():
        try:
            os.chmod(db_path.parent, 0o700)
        except OSError:
            pass
    for candidate in (
        db_path,
        Path(f"{db_path}-wal"),
        Path(f"{db_path}-shm"),
    ):
        if candidate.exists() and not candidate.is_symlink():
            try:
                os.chmod(candidate, 0o600)
            except OSError:
                pass


class MemoryStore:
    """SQLite store for short-lived Session Memory and append-only Audit Log."""

    def __init__(
        self,
        db_path: Path | str | None = None,
        *,
        clock_ms: Callable[[], int] = _default_clock_ms,
    ) -> None:
        self._db_path = (
            Path(db_path) if db_path is not None else default_memory_db_path()
        )
        self._clock_ms = clock_ms
        self._lock = threading.Lock()
        self._ensure_schema()

    @property
    def db_path(self) -> Path:
        return self._db_path

    @contextmanager
    def _connect(self) -> Iterator[sqlite3.Connection]:
        parent = self._db_path.parent
        existed = parent.exists()
        parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        is_app_dir = parent.name.lower() in {"ultron", "com.ultron.assistant"}
        conn = sqlite3.connect(self._db_path, timeout=15.0)
        # Never chmod shared pre-existing system directories such as /tmp.
        _enforce_private_permissions(self._db_path, chmod_parent=(not existed or is_app_dir))
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA busy_timeout=15000")
        conn.execute("PRAGMA synchronous=NORMAL")
        try:
            yield conn
            conn.commit()
        except Exception:
            conn.rollback()
            raise
        finally:
            conn.close()

    def _ensure_schema(self) -> None:
        with self._lock, self._connect() as conn:
            mode_row = conn.execute("PRAGMA journal_mode").fetchone()
            if mode_row is None or str(mode_row[0]).lower() != "wal":
                conn.execute("PRAGMA journal_mode=WAL")
            _enforce_private_permissions(self._db_path)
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
        timeout_ms = _validate_positive_timeout_ms(idle_timeout_seconds)
        row = conn.execute(
            "SELECT last_activity_ms FROM session_state WHERE session_key = ?",
            (_DEFAULT_SESSION_KEY,),
        ).fetchone()
        if row is None:
            return False
        elapsed_ms = now_ms - int(row["last_activity_ms"])
        if elapsed_ms > timeout_ms:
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

    def expire_if_idle(
        self,
        *,
        idle_timeout_seconds: float = DEFAULT_SESSION_TIMEOUT_SECONDS,
    ) -> bool:
        """Proactively wipe expired Session Memory rows from SQLite on disk."""
        now_ms = self._clock_ms()
        with self._lock, self._connect() as conn:
            expired = self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            )
            if expired:
                conn.commit()
            return expired

    def load_active_session_turns(
        self,
        *,
        idle_timeout_seconds: float = DEFAULT_SESSION_TIMEOUT_SECONDS,
    ) -> list[SessionTurn]:
        now_ms = self._clock_ms()
        with self._lock, self._connect() as conn:
            if self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            ):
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
                    sanitize_audit_text(cmd_id),
                    clean_cmd,
                    clean_reply,
                    sanitize_audit_text(tool_name) if tool_name else None,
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
                    "original_command": sanitize_audit_text(
                        clarification.original_command
                    ),
                    "question": sanitize_audit_text(clarification.question),
                    "candidates": [c.to_dict() for c in clarification.candidates],
                    "tool_name": (
                        sanitize_audit_text(clarification.tool_name)
                        if clarification.tool_name
                        else None
                    ),
                    "tool_arguments": sanitize_audit_mapping(
                        clarification.tool_arguments
                    ),
                    "language": sanitize_audit_text(clarification.language) or "en",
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
        clarification_timeout_seconds: float | None = None,
    ) -> PendingClarification | None:
        clar_timeout = (
            clarification_timeout_seconds
            if clarification_timeout_seconds is not None
            else min(idle_timeout_seconds, DEFAULT_CLARIFICATION_TIMEOUT_SECONDS)
        )
        clar_timeout_ms = _validate_positive_timeout_ms(clar_timeout)
        now_ms = self._clock_ms()
        with self._lock, self._connect() as conn:
            if self._expire_if_idle_conn(
                conn,
                idle_timeout_seconds=idle_timeout_seconds,
                now_ms=now_ms,
            ):
                conn.commit()
                return None
            row = conn.execute(
                "SELECT pending_clarification_json FROM session_state WHERE session_key = ?",
                (_DEFAULT_SESSION_KEY,),
            ).fetchone()
            if row is None or not row["pending_clarification_json"]:
                return None
            parsed = json.loads(str(row["pending_clarification_json"]))
            created_at_ms = int(parsed.get("created_at_ms", 0))
            if created_at_ms > 0 and now_ms - created_at_ms >= clar_timeout_ms:
                conn.execute(
                    "UPDATE session_state SET pending_clarification_json = NULL WHERE session_key = ?",
                    (_DEFAULT_SESSION_KEY,),
                )
                conn.commit()
                return None
        cands = ClarificationCandidate.parse_list(parsed.get("candidates"))
        raw_tool_args = parsed.get("tool_arguments")
        tool_args = (
            sanitize_audit_mapping(dict(raw_tool_args))
            if isinstance(raw_tool_args, dict)
            else None
        )
        return PendingClarification(
            original_command=str(parsed.get("original_command", "")),
            question=str(parsed.get("question", "")),
            candidates=cands,
            tool_name=parsed.get("tool_name"),
            tool_arguments=tool_args,
            language=str(parsed.get("language", "en")),
            created_at_ms=created_at_ms,
        )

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
        created_at = format_iso_utc(now_ms)
        clean_id = sanitize_audit_text(cmd_id)
        clean_cmd = sanitize_audit_text(command_text)
        clean_status = sanitize_audit_text(voiceprint_status) or "unknown"
        clean_handled = sanitize_audit_text(handled_by)
        clean_action = sanitize_audit_text(action)
        clean_tool = sanitize_audit_text(tool_name) if tool_name else None
        clean_summary = sanitize_audit_text(action_summary) if action_summary else None
        clean_outcome = sanitize_audit_text(outcome)
        clean_reply = sanitize_audit_text(reply_text)
        clean_err = sanitize_audit_text(error_code) if error_code else None
        with self._lock, self._connect() as conn:
            cur = conn.execute(
                """
                INSERT INTO audit_log (
                    created_at, created_at_ms, cmd_id, command_text,
                    voiceprint_status, voiceprint_score, handled_by, action,
                    tool_tier, tool_name, action_summary, outcome, reply_text, error_code
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    created_at,
                    now_ms,
                    clean_id,
                    clean_cmd,
                    clean_status,
                    voiceprint_score,
                    clean_handled,
                    clean_action,
                    tool_tier,
                    clean_tool,
                    clean_summary,
                    clean_outcome,
                    clean_reply,
                    clean_err,
                ),
            )
            row_id = int(cur.lastrowid)
            conn.commit()
        return AuditLogEntry(
            id=row_id,
            created_at=created_at,
            created_at_ms=now_ms,
            cmd_id=clean_id,
            command_text=clean_cmd,
            voiceprint_status=clean_status,
            voiceprint_score=voiceprint_score,
            handled_by=clean_handled,
            action=clean_action,
            tool_tier=tool_tier,
            tool_name=clean_tool,
            action_summary=clean_summary,
            outcome=clean_outcome,
            reply_text=clean_reply,
            error_code=clean_err,
        )

    @staticmethod
    def _append_date_range_clauses(
        clauses: list[str],
        params: list[object],
        date_range: AuditDateRange,
    ) -> None:
        if date_range.start_at and date_range.start_at.strip():
            clauses.append("created_at_ms >= ?")
            params.append(
                parse_iso_timestamp_ms(
                    date_range.start_at, end_of_day_if_date=False
                )
            )
        if date_range.end_at and date_range.end_at.strip():
            clauses.append("created_at_ms <= ?")
            params.append(
                parse_iso_timestamp_ms(date_range.end_at, end_of_day_if_date=True)
            )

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
            escaped = (
                search.strip()
                .replace("\\", "\\\\")
                .replace("%", "\\%")
                .replace("_", "\\_")
            )
            like = f"%{escaped}%"
            clauses.append(
                "(command_text LIKE ? ESCAPE '\\' OR reply_text LIKE ? ESCAPE '\\' "
                "OR COALESCE(tool_name, '') LIKE ? ESCAPE '\\' "
                "OR COALESCE(action_summary, '') LIKE ? ESCAPE '\\' "
                "OR action LIKE ? ESCAPE '\\')"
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
        self._append_date_range_clauses(
            clauses, params, AuditDateRange(start_at=start_at, end_at=end_at)
        )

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
            self._append_date_range_clauses(
                clauses, params, AuditDateRange(start_at=start_at, end_at=end_at)
            )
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


class MemoryRuntimeRegistry:
    """Typed process-level cache of MemoryStore instances keyed by resolved DB path."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._stores: dict[Path, MemoryStore] = {}

    def resolve_current(self) -> MemoryStore:
        db_path = default_memory_db_path().resolve()
        with self._lock:
            store = self._stores.get(db_path)
            if store is None:
                store = MemoryStore(db_path=db_path, clock_ms=_default_clock_ms)
                self._stores[db_path] = store
            return store


MEMORY_RUNTIME = MemoryRuntimeRegistry()
