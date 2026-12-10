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
            owner_authorized=True,
        )
        print(json.dumps({"deleted": deleted, "scope": scope}))
        return 0

    return 1


if __name__ == "__main__":
    raise SystemExit(main())
