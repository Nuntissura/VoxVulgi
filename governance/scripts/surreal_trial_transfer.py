"""Transfer the clone-only VoxVulgi SurrealDB trial schema and roll queue state back."""

from collections.abc import Iterable
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import tempfile
import sys

# The legacy rehearsal keeps its I/O guard and shares the product key and scan contract.
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "product/engine/resources/tooling"))
from voxvulgi_surreal_transfer_schema import (
    BODY_BUDGET_BYTES, HELD_TABLES, INDEXES, KEYS, PAGE_SIZE, PROVIDER_KEYS, WORKER_KEYS,
    _count, _native_pages,
)

TRIAL_HOME = Path(__file__).resolve().parents[2] / ".local" / "wp0350_surreal_trial"
QUEUE_KEYS = ("jobs_queue_paused", "jobs_recurring_paused")
QUEUE_TABLES = ("job", "job_attempt", "job_selected_download", "media_source_identity", "meta")
REPLACEABLE_KEYS = ("job_attempt", "job_selected_download")


def _scope(trial_root: Path) -> Path:
    root = Path(trial_root).resolve(strict=True)
    if TRIAL_HOME.resolve(strict=True) != TRIAL_HOME or not root.is_relative_to(TRIAL_HOME):
        raise ValueError("Transfer requires a run directory under the disposable trial root")
    return root


def _owned_database(database, root: Path) -> None:
    run_dir = Path(database.run_dir).resolve(strict=True)
    if not run_dir.is_relative_to(root) or not database.pid:
        raise ValueError("Transfer requires the running SurrealDB trial server for this run")


def _source(source: Path) -> Path:
    source = Path(source).resolve(strict=True)
    backup_root = (Path(os.environ["LOCALAPPDATA"]) / "VoxVulgi_update_backups").resolve(strict=True)
    live_root = (Path(os.environ["APPDATA"]) / "com.voxvulgi.voxvulgi").resolve()
    receipt_path = source.with_name("pre_stop_receipt.json")
    if (source.name != "pre_stop_app.sqlite" or not source.is_relative_to(backup_root)
            or source.is_relative_to(live_root)):
        raise ValueError("Transfer requires a verified pre-stop backup")
    receipt = json.loads(receipt_path.read_text(encoding="utf-8-sig"))
    wal = source.with_name(source.name + "-wal")
    if receipt.get("quick_check") != "ok" or wal.exists() and wal.stat().st_size:
        raise ValueError("Backup verification is missing or the backup has an uncheckpointed WAL")
    return source


def _backup_connection(source: Path) -> sqlite3.Connection:
    conn = sqlite3.connect(source.as_uri() + "?mode=ro&immutable=1", uri=True)
    conn.row_factory = sqlite3.Row
    return conn


def _sql_where(table: str) -> tuple[str, tuple[str, ...]]:
    if table == "meta":
        return " WHERE key IN (?,?)", QUEUE_KEYS
    return "", ()


def _columns(conn: sqlite3.Connection, table: str) -> tuple[str, ...]:
    fields = conn.execute(f'PRAGMA table_xinfo("{table}")').fetchall()
    actual_pk = tuple(row[1] for row in sorted(fields, key=lambda row: row[5]) if row[5])
    if actual_pk != KEYS[table] or any(row[6] for row in fields):
        raise ValueError(f"Unsupported SQLite schema for {table}")
    return tuple(row[1] for row in fields)


def _record_key(table: str, row: dict) -> str:
    return "__".join(str(row[field]) for field in KEYS[table])


def _record(table: str, row: sqlite3.Row) -> dict:
    values = dict(row)
    record_id = _record_key(table, values)
    if "id" in values:
        values["vv_id"] = values.pop("id")
    values["id"] = record_id
    return values


def _pages(records: Iterable[dict]) -> Iterable[list[dict]]:
    batch, payload_size = [], 0
    for record in records:
        size = len(json.dumps(record, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")) + 1
        if size > BODY_BUDGET_BYTES:
            raise ValueError("One migration row exceeds the trial RPC size limit")
        if batch and (len(batch) >= PAGE_SIZE or payload_size + size > BODY_BUDGET_BYTES):
            yield batch
            batch, payload_size = [], 0
        batch.append(record)
        payload_size += size
    if batch:
        yield batch


def _source_digest(source: Path) -> str:
    with source.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def import_backup(database, source: Path, trial_root: Path, *, worker_tables: bool = False,
                  provider_tables: bool = False) -> dict:
    """Initialize a fresh native SurrealDB namespace from a verified immutable backup."""
    root = _scope(trial_root)
    _owned_database(database, root)
    source = _source(source)
    info, = database.query("INFO FOR DB")
    if info.get("tables"):
        raise ValueError("Import requires a fresh SurrealDB database")
    source_hash = _source_digest(source)
    receipt = json.loads(source.with_name("pre_stop_receipt.json").read_text(encoding="utf-8-sig"))
    counts = {}
    tables = (*HELD_TABLES, *WORKER_KEYS) if worker_tables or provider_tables else HELD_TABLES
    if provider_tables:
        tables = (*tables, *PROVIDER_KEYS)
    with closing(_backup_connection(source)) as conn:
        for table in tables:
            _columns(conn, table)
            where, params = _sql_where(table)
            rows = conn.execute(f'SELECT * FROM "{table}"{where}', params)
            database.query(f"DEFINE TABLE {table} SCHEMALESS")
            count = 0
            for batch in _pages(_record(table, row) for row in rows):
                database.query(f"INSERT INTO {table} $rows RETURN NONE", {"rows": batch})
                count += len(batch)
            if _count(database, table) != count or receipt["counts"].get(table, count) != count:
                raise ValueError(f"Source and destination counts differ for {table}")
            counts[table] = count
    database.query(";\n".join(
        f"DEFINE INDEX {name} ON {table} FIELDS {fields}" for name, table, fields in INDEXES
    ) + ";")
    if worker_tables or provider_tables:
        database.query(
            "DEFINE INDEX idx_vv_image_alias_url ON media_source_alias FIELDS source_url;"
            "DEFINE INDEX idx_vv_image_retry_due ON image_member_retry FIELDS job_id,not_before_ms;"
            "DEFINE INDEX idx_vv_download_lineage_job ON library_download_lineage FIELDS source_job_id,source_job_attempt_no;"
        )
    if provider_tables:
        database.query(
            "DEFINE INDEX idx_vv_provider_members ON provider_subscription_item FIELDS service,subscription_id;"
            "DEFINE INDEX idx_vv_instagram_source ON instagram_subscription FIELDS source_url;"
            "DEFINE INDEX idx_vv_tiktok_source ON tiktok_subscription FIELDS source_url;"
        )
    database.query(
        "CREATE trial_profile:source CONTENT {sqlite_sha256:$sha256, rows:$counts} RETURN NONE",
        {"sha256": source_hash, "counts": counts},
    )
    return {"counts": counts, "source_sha256": source_hash}


def _stage_table(conn: sqlite3.Connection, database, table: str) -> tuple[str, ...]:
    columns = _columns(conn, table)
    pk = KEYS[table]
    required = {field[1] for field in conn.execute(f'PRAGMA table_xinfo("{table}")')
                if field[3] or field[5]}
    temp = f"vv_transfer_{table}"
    field_list = ", ".join(f'"{field}"' for field in columns)
    key_list = ", ".join(f'"{field}"' for field in pk)
    placeholders = ", ".join("?" for _ in columns)
    conn.execute(f'CREATE TEMP TABLE "{temp}" AS SELECT {field_list} FROM "{table}" WHERE 0')
    conn.execute(f'CREATE UNIQUE INDEX "{temp}_pk" ON "{temp}"({key_list})')
    count = 0
    for page in _native_pages(database, table):
        values = []
        for row in page:
            original = {name: row.get("vv_id" if name == "id" else name) for name in columns}
            if any(original[name] is None for name in required):
                raise ValueError(f"Required SQLite fields missing from {table}")
            if row["vv_transfer_key"] != _record_key(table, original):
                raise ValueError(f"Record ID mismatch in {table}")
            if table == "meta" and original["key"] not in QUEUE_KEYS:
                raise ValueError("Only queue settings are accepted during rollback")
            values.append(tuple(original[name] for name in columns))
        conn.executemany(f'INSERT INTO "{temp}" VALUES ({placeholders})', values)
        count += len(values)
    if count != _count(database, table) or table == "meta" and count != len(QUEUE_KEYS):
        raise ValueError(f"Failed to stage all rows for {table}")
    return columns


def _key_match(table: str, left: str, right: str) -> str:
    return " AND ".join(f'{left}."{key}" IS {right}."{key}"' for key in KEYS[table])


def _delete_removed(conn: sqlite3.Connection, table: str) -> int:
    temp = f"vv_transfer_{table}"
    where, args = _sql_where(table)
    scoped_where = f"{where} AND" if where else " WHERE"
    absent = f'NOT EXISTS (SELECT 1 FROM "{temp}" AS wanted WHERE {_key_match(table, "existing", "wanted")})'
    query = f'FROM "{table}" AS existing{scoped_where} {absent}'
    if table not in REPLACEABLE_KEYS:
        if conn.execute(f"SELECT 1 {query} LIMIT 1", args).fetchone():
            raise ValueError(f"Rollback would delete baseline records from {table}")
        return 0
    return conn.execute(f"DELETE {query}", args).rowcount


def _upsert_changed(conn: sqlite3.Connection, table: str, columns: tuple[str, ...]) -> int:
    pk = KEYS[table]
    fields = ", ".join(f'"{name}"' for name in columns)
    keys = ", ".join(f'"{name}"' for name in pk)
    changes = [name for name in columns if name not in pk]
    assignments = ", ".join(f'"{name}" = excluded."{name}"' for name in changes)
    comparisons = " OR ".join(f'"{table}"."{name}" IS NOT excluded."{name}"' for name in changes)
    return conn.execute(
        f'INSERT INTO "{table}"({fields}) SELECT {fields} FROM "vv_transfer_{table}" WHERE true '
        f"ON CONFLICT({keys}) DO UPDATE SET {assignments} WHERE {comparisons}"
    ).rowcount


def _check_rollback(conn: sqlite3.Connection, table: str, columns: tuple[str, ...]) -> None:
    fields = ", ".join(f'"{name}"' for name in columns)
    where, args = _sql_where(table)
    existing = f'SELECT {fields} FROM "{table}"{where}'
    wanted = f'SELECT {fields} FROM "vv_transfer_{table}"'
    for a, b in ((existing, wanted), (wanted, existing)):
        if conn.execute(f"{a} EXCEPT {b} LIMIT 1", args).fetchone() is not None:
            raise ValueError(f"SQLite rollback content differs for {table}")


def rollback(database, source: Path, destination: Path, trial_root: Path) -> dict:
    """Create a new SQLite file from the baseline and native committed queue state.

    Stop the disposable VoxVulgi writer first. The native store stays open for reads.
    """
    root = _scope(trial_root)
    _owned_database(database, root)
    source = _source(source)
    destination = Path(destination).resolve()
    if not destination.is_relative_to(root) or destination.exists():
        raise ValueError("SQLite rollback output must be a fresh file inside the trial run")
    destination.parent.mkdir(parents=True, exist_ok=True)
    source_hash = _source_digest(source)
    recorded, = database.query("SELECT VALUE sqlite_sha256 FROM ONLY trial_profile:source")
    if recorded != source_hash:
        raise ValueError("Rollback baseline differs from the imported SQLite backup")
    handle, raw_staged = tempfile.mkstemp(prefix="rollback_", suffix=".partial", dir=destination.parent)
    os.close(handle)
    staged = Path(raw_staged)
    try:
        with source.open("rb") as original, staged.open("wb") as copy:
            shutil.copyfileobj(original, copy, length=8 * 1024 * 1024)
        with closing(sqlite3.connect(staged, isolation_level=None)) as conn:
            conn.execute("PRAGMA foreign_keys=ON")
            conn.execute("PRAGMA journal_mode=DELETE")
            conn.execute("PRAGMA synchronous=FULL")
            conn.execute("BEGIN IMMEDIATE")
            columns = {table: _stage_table(conn, database, table) for table in QUEUE_TABLES}
            changes = {}
            for table in reversed(QUEUE_TABLES):
                changes[table] = {"removed": _delete_removed(conn, table)}
            for table in QUEUE_TABLES:
                changes[table]["inserted_or_updated"] = _upsert_changed(conn, table, columns[table])
                _check_rollback(conn, table, columns[table])
            if conn.execute("PRAGMA foreign_key_check").fetchone() is not None:
                raise ValueError("SQLite rollback failed foreign-key verification")
            conn.execute("COMMIT")
        with closing(sqlite3.connect(staged.as_uri() + "?mode=ro", uri=True)) as verifier:
            if verifier.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
                raise ValueError("SQLite rollback failed independent reopen and quick_check")
        os.link(staged, destination)
        return {"changes": changes, "quick_check": "ok", "source_sha256": source_hash}
    finally:
        staged.unlink(missing_ok=True)
