from pathlib import Path

import pytest


@pytest.fixture(autouse=True)
def _isolated_memory_db(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> Path:
    db_path = tmp_path / "ultron_memory.db"
    monkeypatch.setenv("ULTRON_MEMORY_DB_PATH", str(db_path))
    return db_path
