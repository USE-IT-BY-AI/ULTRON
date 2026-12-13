from __future__ import annotations

import argparse
import json
from typing import Literal

from app.memory.store import MemoryStore


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="ULTRON SQLite Audit Log Owner CLI")
    parser.add_argument("--db", default=None, help="Path to SQLite memory DB")
    sub = parser.add_subparsers(dest="subcommand", required=True)

    query_p = sub.add_parser("query")
    query_p.add_argument("--search", default=None)
    query_p.add_argument("--outcome", default=None)
    query_p.add_argument("--voiceprint-status", default=None)
    query_p.add_argument("--tool-name", default=None)
    query_p.add_argument("--start-at", default=None)
    query_p.add_argument("--end-at", default=None)
    query_p.add_argument("--limit", type=int, default=100)
    query_p.add_argument("--offset", type=int, default=0)

    purge_p = sub.add_parser("purge")
    purge_p.add_argument("--scope", choices=("all", "date_range"), required=True)
    purge_p.add_argument("--start-at", default=None)
    purge_p.add_argument("--end-at", default=None)

    append_p = sub.add_parser("append")
    append_p.add_argument("--cmd-id", required=True)
    append_p.add_argument("--command-text", required=True)
    append_p.add_argument("--voiceprint-status", required=True)
    append_p.add_argument("--voiceprint-score", type=float, default=None)
    append_p.add_argument("--handled-by", required=True)
    append_p.add_argument("--action", required=True)
    append_p.add_argument("--outcome", required=True)
    append_p.add_argument("--reply-text", default="")
    append_p.add_argument("--error-code", default=None)

    args = parser.parse_args(argv)
    store = MemoryStore(db_path=args.db)

    if args.subcommand == "query":
        res = store.query_audit_entries(
            search=args.search,
            outcome=args.outcome,
            voiceprint_status=args.voiceprint_status,
            tool_name=args.tool_name,
            start_at=args.start_at,
            end_at=args.end_at,
            limit=args.limit,
            offset=args.offset,
        )
        print(json.dumps(res.to_dict()))
        return 0

    if args.subcommand == "purge":
        scope: Literal["all", "date_range"] = args.scope
        deleted = store.purge_audit_entries(
            scope=scope,
            start_at=args.start_at,
            end_at=args.end_at,
        )
        print(json.dumps({"deleted": deleted, "scope": scope}))
        return 0

    if args.subcommand == "append":
        entry = store.append_audit_entry(
            cmd_id=args.cmd_id,
            command_text=args.command_text,
            voiceprint_status=args.voiceprint_status,
            voiceprint_score=args.voiceprint_score,
            handled_by=args.handled_by,
            action=args.action,
            outcome=args.outcome,
            reply_text=args.reply_text,
            error_code=args.error_code,
        )
        print(json.dumps(entry.to_dict()))
        return 0

    return 1


if __name__ == "__main__":
    raise SystemExit(main())
