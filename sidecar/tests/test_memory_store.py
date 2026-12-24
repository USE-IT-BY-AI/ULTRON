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
    assert sanitize_audit_text("xi-api-key: xi-secret-12345678") == "xi-api-key=[REDACTED]"
    assert "refreshVal1" not in sanitize_audit_text("refresh_token=refreshVal1 access_token=accessVal2 client_secret=clientVal3 cookie: sid=cookieVal4")
    assert "querySecret99" not in sanitize_audit_text("https://example.com/v1?key=querySecret99&foo=bar")
    assert "querySecret88" not in sanitize_audit_text("https://example.com/v1?a=1&key=querySecret88")
    assert "phrase" not in sanitize_audit_text("my password is correct horse battery staple.")
    assert "سريجدا" not in sanitize_audit_text("كَلِمَةُ السِّرِّ هِيَ سريجدا 12345.")
    assert "مَرْحَبًا" in sanitize_audit_text("مَرْحَبًا، كَلِمَةُ السِّرِّ هِيَ سريجدا.")
    assert "باسوردسري" not in sanitize_audit_text("باسوورد باسوردسري")
    assert "998877" not in sanitize_audit_text("الرقم السري 998877")
    assert "كلمهالسر" not in sanitize_audit_text("كلمه السر كلمهالسر")
    # URL-safe base64 blob and wrapped lines
    url_safe_blob = "A" * 24 + "-" + "B" * 24 + "_" + "C" * 20
    assert url_safe_blob not in sanitize_audit_text(url_safe_blob)
    wrapped_blob = ("QmFzZTY0" * 5) + "\n" + ("U2VjcmV0" * 5)
    assert "QmFzZTY0" not in sanitize_audit_text(wrapped_blob)

    # POSIX 0700 directory & 0600 SQLite files (including -wal / -shm when present)
    import os
    import stat

    priv_dir = tmp_path / "secure_store"
    priv_db = priv_dir / "ultron_priv.db"
    priv_store = MemoryStore(db_path=priv_db, clock_ms=fake_clock_ms)
    priv_store.append_session_turn(
        cmd_id="cmd-perm",
        command_text="hello",
        reply_text="hi",
        idle_timeout_seconds=300,
    )
    if os.name == "posix":
        assert stat.S_IMODE(priv_dir.stat().st_mode) == 0o700
        assert stat.S_IMODE(priv_db.stat().st_mode) == 0o600
        for suffix in ("-wal", "-shm"):
            sidecar = Path(f"{priv_db}{suffix}")
            if sidecar.exists():
                assert stat.S_IMODE(sidecar.stat().st_mode) == 0o600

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


def test_elevenlabs_voice_id_is_url_encoded(monkeypatch: pytest.MonkeyPatch) -> None:
    import asyncio
    from app.speech.cloud_tts import CloudTtsClient
    from app.speech.config import RuntimeTtsConfig
    from app.speech.wav_utils import pcm16_to_wav_bytes

    captured_urls: list[str] = []

    async def fake_post_audio(
        self: CloudTtsClient,
        url: str,
        *,
        headers: dict[str, str],
        body: dict[str, object],
        api_key: str,
    ) -> bytes:
        captured_urls.append(url)
        return pcm16_to_wav_bytes(b"\x00\x00" * 10, sample_rate=22_050, channels=1)

    monkeypatch.setattr(CloudTtsClient, "_post_audio", fake_post_audio)
    client = CloudTtsClient()
    cfg = RuntimeTtsConfig(
        provider="elevenlabs",
        voice="../evil?x=1#frag",
        api_key="xi-test-key",
    )
    asyncio.run(client.synthesize("hello", language="en", config=cfg))
    assert len(captured_urls) == 1
    assert "/text-to-speech/..%2Fevil%3Fx%3D1%23frag?output_format=pcm_22050" in captured_urls[0]

    # Whitespace voice ID falls back to default ElevenLabs voice safely.
    ws_cfg = RuntimeTtsConfig(provider="elevenlabs", voice="   ", api_key="xi-test-key")
    asyncio.run(client.synthesize("hello", language="en", config=ws_cfg))
    assert "/text-to-speech/21m00Tcm4TlvDq8ikWAM?output_format=pcm_22050" in captured_urls[1]


def test_memory_store_closes_sqlite_connections_and_blocks_disallowed_urls(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import sqlite3
    from app.speech.http_utils import is_valid_http_url

    closed_count = 0
    real_connect = sqlite3.connect

    class _TrackingConn(sqlite3.Connection):
        def close(self) -> None:
            nonlocal closed_count
            closed_count += 1
            super().close()

    def tracking_connect(*args, **kwargs):
        kwargs["factory"] = _TrackingConn
        return real_connect(*args, **kwargs)

    monkeypatch.setattr(sqlite3, "connect", tracking_connect)
    store = MemoryStore(db_path=tmp_path / "close_check.db")
    store.append_session_turn(
        cmd_id="c1",
        command_text="hi",
        reply_text="hello",
        idle_timeout_seconds=300,
    )
    assert closed_count >= 2

    # URL validation rejects userinfo, metadata IPs, and link-local/unspecified addresses.
    for bad_url in (
        "https://user:pass@example.com/v1",
        "http://169.254.169.254/latest/meta-data",
        "http://[fd00:ec2::254]/v1",
        "http://0.0.0.0:8080/v1",
        "http://metadata.google.internal/v1",
        "https://:bad/v1",
    ):
        assert is_valid_http_url(bad_url) is False, f"should reject {bad_url}"
    assert is_valid_http_url("http://127.0.0.1:11434/v1") is True
    assert is_valid_http_url("https://api.openai.com/v1") is True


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


def test_query_audit_entries_escapes_sql_like_wildcards(tmp_path: Path) -> None:
    db_path = tmp_path / "like.db"
    store = MemoryStore(db_path=db_path, clock_ms=lambda: 1_700_000_000_000)
    store.append_audit_entry(
        cmd_id="cmd-pct",
        command_text="Set brightness to 50%",
        voiceprint_status="ptt_bypass",
        voiceprint_score=1.0,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="set_system_setting",
        action_summary="brightness(50%)",
        outcome="success",
        reply_text="Done.",
    )
    store.append_audit_entry(
        cmd_id="cmd-plain",
        command_text="Set brightness to fifty",
        voiceprint_status="ptt_bypass",
        voiceprint_score=1.0,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="set_system_setting",
        action_summary="brightness(50)",
        outcome="success",
        reply_text="Done.",
    )
    store.append_audit_entry(
        cmd_id="cmd-under",
        command_text="Run list_files now",
        voiceprint_status="ptt_bypass",
        voiceprint_score=1.0,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="list_files",
        action_summary="list_files",
        outcome="success",
        reply_text="Done.",
    )
    store.append_audit_entry(
        cmd_id="cmd-no-under",
        command_text="Run listXfiles now",
        voiceprint_status="ptt_bypass",
        voiceprint_score=1.0,
        handled_by="router",
        action="tool_call",
        tool_tier=1,
        tool_name="open_application",
        action_summary="listXfiles",
        outcome="success",
        reply_text="Done.",
    )

    pct_res = store.query_audit_entries(search="%")
    assert [e.cmd_id for e in pct_res.entries] == ["cmd-pct"]

    under_res = store.query_audit_entries(search="list_files")
    assert [e.cmd_id for e in under_res.entries] == ["cmd-under"]


