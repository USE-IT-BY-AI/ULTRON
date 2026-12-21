from pathlib import Path
import sqlite3

import pytest

from app.memory.store import (
    DEFAULT_SESSION_TIMEOUT_SECONDS,
    AuditLogEntry,
    AuditPurgeScope,
    ClarificationCandidate,
    MemoryStore,
    PendingClarification,
    sanitize_audit_text,
)


def test_session_memory_retains_turns_within_timeout_and_clears_after_expiry(
    tmp_path: Path,
) -> None:
    now_ms = 1_700_000_000_000

    def fake_clock_ms() -> int:
        return now_ms

    db_path = tmp_path / "ultron_memory.db"
    store = MemoryStore(db_path=db_path, clock_ms=fake_clock_ms)
    assert DEFAULT_SESSION_TIMEOUT_SECONDS == 300
    assert sanitize_audit_text("x-api-key: sk-secret-12345678") == "x-api-key=[REDACTED]"
    assert sanitize_audit_text("x_api_key=sk-secret-87654321") == "x_api_key=[REDACTED]"

    store.append_session_turn(
        cmd_id="cmd-1",
        command_text="Open report.pdf",
        reply_text="Opening report.pdf.",
        tool_name="search_files",
        target_summary="report.pdf",
        idle_timeout_seconds=300,
    )

    active = store.load_active_session_turns(idle_timeout_seconds=300)
    assert len(active) == 1
    assert active[0].command_text == "Open report.pdf"
    assert active[0].target_summary == "report.pdf"

    # Still valid at 299s
    now_ms += 299_000
    assert len(store.load_active_session_turns(idle_timeout_seconds=300)) == 1

    # Expired at 301s -> automatically cleared from SQLite
    now_ms += 2_000
    assert store.expire_if_idle(idle_timeout_seconds=300) is True
    with sqlite3.connect(db_path) as conn:
        remaining = conn.execute("SELECT COUNT(*) FROM session_turns").fetchone()[0]
    assert remaining == 0

    with pytest.raises(ValueError):
        store.load_active_session_turns(idle_timeout_seconds=0)

    # PendingClarification tool_arguments & candidate arguments are sanitized before SQLite persistence
    store.set_pending_clarification(
        PendingClarification(
            original_command="Send token password is myVoicePassword99",
            question="Which contact?",
            candidates=(
                ClarificationCandidate.from_raw(
                    {
                        "label": "Ahmed",
                        "arguments": {
                            "password": "secret-cand-password",
                            "audio_base64": "BBBB",
                        },
                    }
                )
                or ClarificationCandidate(label="Ahmed"),
            ),
            tool_name="send_message",
            tool_arguments={
                "api_key": "sk-clarify-secret-99999999",
                "password": "plain-tool-password",
                "body": "كلمة السر هي سري9988",
            },
        ),
        idle_timeout_seconds=300,
    )
    with sqlite3.connect(db_path) as conn:
        raw_pending = conn.execute(
            "SELECT pending_clarification_json FROM session_state"
        ).fetchone()[0]
    assert "myVoicePassword99" not in raw_pending
    assert "secret-cand-password" not in raw_pending
    assert "sk-clarify-secret-99999999" not in raw_pending
    assert "plain-tool-password" not in raw_pending
    assert "سري9988" not in raw_pending
    assert "myVoiceSecret42" not in sanitize_audit_text(
        "My password is myVoiceSecret42."
    )
    escaped_sanitized = sanitize_audit_text(
        '{"password": "my\\"escapedSecret99", "note": "ok"}'
    )
    assert "escapedSecret99" not in escaped_sanitized
    assert "ok" in escaped_sanitized


def test_pending_clarification_expires_after_followup_window_while_retaining_session_turns(
    tmp_path: Path,
) -> None:
    from app.memory.store import DEFAULT_CLARIFICATION_TIMEOUT_SECONDS

    now_ms = 1_700_000_000_000
    store = MemoryStore(db_path=tmp_path / "clarify_ttl.db", clock_ms=lambda: now_ms)
    store.append_session_turn(
        cmd_id="cmd-turn-1",
        command_text="Open report",
        reply_text="Which report?",
        idle_timeout_seconds=300,
    )
    store.set_pending_clarification(
        PendingClarification(
            original_command="Open report",
            question="Which report?",
            candidates=(ClarificationCandidate(label="Q4.pdf"),),
            created_at_ms=now_ms,
        ),
        idle_timeout_seconds=300,
    )

    assert store.get_active_clarification(idle_timeout_seconds=300) is not None
    now_ms += int((DEFAULT_CLARIFICATION_TIMEOUT_SECONDS + 1.0) * 1000)

    # Follow-up clarification expired after ~15s window, while 5-min session turns stay active
    assert store.get_active_clarification(idle_timeout_seconds=300) is None
    assert len(store.load_active_session_turns(idle_timeout_seconds=300)) == 1


def test_audit_log_redacts_secrets_and_binary_enforces_append_only_and_supports_owner_purge(
    tmp_path: Path,
) -> None:
    now_ms = 1_700_000_000_000  # 2023-11-14T22:13:20Z

    def fake_clock_ms() -> int:
        return now_ms

    db_path = tmp_path / "ultron_audit.db"
    store = MemoryStore(db_path=db_path, clock_ms=fake_clock_ms)

    entry1 = store.append_audit_entry(
        cmd_id="cmd-1",
        command_text="Use api_key=sk-secret-value-123456 and password=hunter2",
        voiceprint_status="verified_standard",
        voiceprint_score=0.71,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="open_application",
        action_summary='{"app_name":"Safari","audio_base64":"AAAA","screenshot_base64":"BBBB"}',
        outcome="success",
        reply_text="Opened Safari with Bearer tok_secret_987654321",
    )
    assert isinstance(entry1, AuditLogEntry)
    assert "sk-secret-value-123456" not in entry1.command_text
    assert "hunter2" not in entry1.command_text
    assert "AAAA" not in (entry1.action_summary or "")
    assert "BBBB" not in (entry1.action_summary or "")
    assert "tok_secret_987654321" not in entry1.reply_text

    now_ms += 86_400_000  # +1 day (2023-11-15)
    store.append_audit_entry(
        cmd_id="cmd-2",
        command_text="Delete old draft",
        voiceprint_status="verified_strict",
        voiceprint_score=0.89,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="trash_file",
        action_summary="trash_file(/tmp/draft.txt)",
        outcome="rejected",
        reply_text="Cancelled trash_file.",
    )

    # SQLite triggers forbid edits/deletes outside explicit Owner purge
    with sqlite3.connect(db_path) as conn:
        with pytest.raises(sqlite3.IntegrityError):
            conn.execute("UPDATE audit_log SET command_text = 'tampered'")
        with pytest.raises(sqlite3.IntegrityError):
            conn.execute("DELETE FROM audit_log WHERE cmd_id = 'cmd-1'")

    # Search and filter
    filtered = store.query_audit_entries(
        search="draft",
        outcome="rejected",
        voiceprint_status="verified_strict",
    )
    assert filtered.total_count == 1
    assert filtered.entries[0].cmd_id == "cmd-2"

    # Owner date-range purge (only day 1: 2023-11-14)
    deleted_range = store.purge_audit_entries(
        scope="date_range",
        start_at="2023-11-14",
        end_at="2023-11-14",
    )
    assert deleted_range == 1
    remaining_after_range = store.query_audit_entries()
    assert remaining_after_range.total_count == 1
    assert remaining_after_range.entries[0].cmd_id == "cmd-2"

    # Owner complete purge
    deleted_all = store.purge_audit_entries(scope="all")
    assert deleted_all == 1
    assert store.query_audit_entries().total_count == 0


def test_memory_cli_queries_and_purges_sqlite_without_sidecar_server(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    import json
    from app.memory.cli import main as cli_main

    db_path = tmp_path / "cli.db"
    store = MemoryStore(db_path=db_path, clock_ms=lambda: 1_700_000_000_000)
    store.append_audit_entry(
        cmd_id="cmd-cli-1",
        command_text="Open Calendar",
        voiceprint_status="ptt_bypass",
        voiceprint_score=1.0,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="open_application",
        action_summary="open_application(Calendar)",
        outcome="success",
        reply_text="Opened Calendar.",
    )

    rc = cli_main(["--db", str(db_path), "query", "--search", "Calendar"])
    assert rc == 0
    queried = json.loads(capsys.readouterr().out)
    assert queried["total_count"] == 1
    assert queried["entries"][0]["cmd_id"] == "cmd-cli-1"

    rc_purge = cli_main(["--db", str(db_path), "purge", "--scope", "all"])
    assert rc_purge == 0
    purged = json.loads(capsys.readouterr().out)
    assert purged["deleted"] == 1

