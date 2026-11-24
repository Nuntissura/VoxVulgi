"""Import the complete SQLite snapshot into an isolated native SurrealDB namespace."""

from base64 import b64decode, b64encode
from collections.abc import Callable, Iterable
from contextlib import closing
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import struct

from voxvulgi_surreal_transfer_schema import BODY_BUDGET_BYTES, INDEXES, KEYS, _count, _native_pages


FORMAT_VERSION = 1
SQLITE_SCHEMA_VERSION = 68
SQLITE_TABLE_COUNT = 74
INSERT_PAGE_SIZE = 1024
MANIFEST = "vv_migration:full"
ROWID = "vv_sqlite_rowid"
BLOB_COLUMNS = "vv_sqlite_blob_columns"
MISSING = object()
IDENTIFIER = re.compile(r"[a-zA-Z_][a-zA-Z_0-9]*\Z")
CANONICAL_UUID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\Z")
TEXT_SENTINEL = "~"
RESERVED = {"vv_id", ROWID, BLOB_COLUMNS, "vv_transfer_key", "vv_transfer_uuid",
            "rowid", "_rowid_", "oid"}
EXTRA_INDEXES = (
    ("idx_vv_image_alias_url", "media_source_alias", "source_url"),
    ("idx_vv_image_retry_due", "image_member_retry", "job_id,not_before_ms"),
    ("idx_vv_download_lineage_job", "library_download_lineage", "source_job_id,source_job_attempt_no"),
    ("idx_vv_provider_members", "provider_subscription_item", "service,subscription_id"),
    ("idx_vv_provider_member_job", "provider_subscription_item", "job_id"),
    ("idx_vv_downloader_policy_scope", "downloader_policy_state", "provider,operation,auth_fingerprint,runtime_epoch"),
    ("idx_vv_instagram_source", "instagram_subscription", "source_url"),
    ("idx_vv_tiktok_source", "tiktok_subscription", "source_url"),
    ("idx_vv_provider_metadata_source", "media_provider_metadata", "service,media_id"),
    ("idx_vv_title_override_source", "media_title_override", "service,media_id"),
    ("idx_vv_attempt_created", "job_attempt", "job_id,created_at_ms"),
    ("idx_vv_job_batch_created", "job", "batch_id,created_at_ms"),
    ("idx_vv_job_item_created", "job", "item_id,created_at_ms"),
    ("idx_vv_job_type_status_created", "job", "type,status,created_at_ms"),
    ("idx_vv_source_identity_library_item", "media_source_identity", "library_item_id"),
    ("idx_vv_search_membership_media", "media_source_membership", "media_id"),
    ("idx_vv_search_override_media", "media_title_override", "media_id"),
    ("idx_vv_search_metadata_media", "media_provider_metadata", "media_id"),
    ("idx_vv_search_item_tag", "library_item_tag", "item_id"),
    ("idx_vv_search_item_smart_tag", "library_item_smart_tag", "item_id"),
    ("idx_vv_search_tag_vv_id", "tag", "vv_id"),
    ("idx_vv_search_smart_tag_vv_id", "smart_tag", "vv_id"),
    ("idx_vv_library_status_created", "library_item", "file_status,created_at_ms"),
    ("idx_vv_library_import_path", "library_item", "media_path.?.lowercase()"),
)


@dataclass(frozen=True)
class TableSpec:
    name: str
    columns: tuple[str, ...]
    primary_key: tuple[str, ...]
    rowid_alias: str | None


@dataclass(frozen=True)
class DatabaseLayout:
    user_version: int
    application_id: int
    encoding: str
    schema: tuple[tuple, ...]
    tables: tuple[TableSpec, ...]
    sequence: tuple[tuple[str, int], ...]


def isolated_root(trial_root: Path) -> Path:
    home = Path(__file__).resolve().parents[4] / ".local"
    root = Path(trial_root).resolve(strict=True)
    if home.resolve(strict=True) != home or root == home or not root.is_relative_to(home):
        raise ValueError("Full transfer requires a run directory under the workspace's isolated .local root")
    return root


def require_contained_file(path: Path, root: Path) -> Path:
    path = Path(path).resolve(strict=True)
    if not path.is_relative_to(root) or not path.is_file():
        raise ValueError("Full transfer input must be a file inside the isolated run")
    return path


def require_owned_database(database, root: Path) -> None:
    run = Path(database.run_dir).resolve(strict=True)
    if run == root or not run.is_relative_to(root) or not database.pid:
        raise ValueError("Full transfer requires a running SurrealDB server owned by the isolated run")


def sha256_file(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def read_layout(conn: sqlite3.Connection) -> DatabaseLayout:
    version = conn.execute("PRAGMA user_version").fetchone()[0]
    application_id = conn.execute("PRAGMA application_id").fetchone()[0]
    encoding = conn.execute("PRAGMA encoding").fetchone()[0]
    schema = tuple(map(tuple, conn.execute(
        "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name"
    )))
    sequence = ()
    if any(name == "sqlite_sequence" and kind == "table" for kind, name, *_ in schema):
        sequence = tuple(map(tuple, conn.execute("SELECT name,seq FROM sqlite_sequence ORDER BY name")))

    tables = []
    entries = conn.execute(
        "SELECT name,type,wr FROM pragma_table_list WHERE schema='main' ORDER BY name"
    )
    for name, kind, without_rowid in entries:
        if name.startswith("sqlite_"):
            continue
        if kind != "table" or without_rowid or name == "vv_migration" or IDENTIFIER.fullmatch(name) is None:
            raise ValueError(f"Unsupported SQLite table shape: {name}")
        fields = list(conn.execute(
            'SELECT name,type,pk,hidden FROM pragma_table_xinfo(?) ORDER BY cid', (name,)
        ))
        if any(hidden or column.lower() in RESERVED or IDENTIFIER.fullmatch(column) is None
               for column, _, _, hidden in fields):
            raise ValueError(f"Unsupported SQLite column shape: {name}")
        columns = tuple(column for column, *_ in fields)
        primary = tuple(column for column, _, pk, _ in sorted(fields, key=lambda field: field[2]) if pk)
        if not primary or name in KEYS and primary != KEYS[name]:
            raise ValueError(f"Unsupported SQLite primary key: {name}")
        aliases = [column for column, declaration, pk, _ in fields
                   if pk == 1 and declaration.upper() == "INTEGER"]
        indexed_primary = conn.execute(
            "SELECT 1 FROM pragma_index_list(?) WHERE origin='pk'", (name,)
        ).fetchone()
        rowid_alias = aliases[0] if len(primary) == 1 and aliases and not indexed_primary else None
        tables.append(TableSpec(name, columns, primary, rowid_alias))
    return DatabaseLayout(version, application_id, encoding, schema, tuple(tables), sequence)


def _record_key(table: TableSpec, values: dict, rowid: int) -> str:
    primary = tuple(values[column] for column in table.primary_key)
    if table.name in KEYS:
        if any(value is None for value in primary):
            raise ValueError(f"Native primary key contains NULL: {table.name}")
        return "__".join(str(value) for value in primary)
    parts = [_typed_value(value) for value in primary]
    if any(value is None for value in primary):
        parts.append(_typed_value(rowid))
    key = json.dumps(parts, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    return hashlib.sha256(key.encode("utf-8")).hexdigest()


def _typed_value(value):
    if isinstance(value, float):
        return ("real", struct.pack(">d", value).hex())
    if isinstance(value, bytes):
        return ("blob", b64encode(value).decode("ascii"))
    return (type(value).__name__, value)


def _same_value(before, after) -> bool:
    if type(before) is not type(after):
        return False
    if isinstance(before, float):
        return struct.pack(">d", before) == struct.pack(">d", after)
    return before == after


def _surreal_record(table: TableSpec, row: tuple) -> dict:
    rowid, *fields = row
    values = dict(zip(table.columns, fields, strict=True))
    record = {"id": _record_key(table, values, rowid), ROWID: rowid}
    blobs = []
    for column, value in values.items():
        field = "vv_id" if column == "id" else column
        if isinstance(value, bytes):
            value = b64encode(value).decode("ascii")
            blobs.append(field)
        record[field] = value
    if blobs:
        record[BLOB_COLUMNS] = blobs
    return record


def _transport_record(record: dict) -> dict:
    fields = {}
    for field, value in record.items():
        uuid_reference = (
            isinstance(value, str) and field.endswith("_id") and CANONICAL_UUID.fullmatch(value)
        )
        if field != "id" and isinstance(value, str) and not uuid_reference:
            value = TEXT_SENTINEL + value
        fields[field] = value
    return fields


def _insert_native_page(database, table: TableSpec, page: list[dict], *, checkpoint: bool = False) -> None:
    insert = f"""
        LET $literal_rows = $rows.map(|$row| object::from_entries(
            object::entries($row).map(|$field| [
                $field[0],
                IF $field[0] != 'id' AND type::is_string($field[1]) {{
                    IF string::starts_with($field[1], '{TEXT_SENTINEL}') {{
                        string::slice($field[1], 1)
                    }} ELSE {{ $field[1] }}
                }} ELSE {{ $field[1] }}
            ])
        ));
        INSERT INTO {table.name} $literal_rows RETURN NONE;
    """
    params = {"rows": page}
    if checkpoint:
        insert = f"""BEGIN TRANSACTION;
            {insert}
            UPDATE {MANIFEST} SET active_table=$table, active_rowid=$rowid RETURN NONE;
            COMMIT TRANSACTION;
        """
        params.update(table=table.name, rowid=page[-1][ROWID])
    database.query(insert, params)


def _insert_pages(rows: Iterable[dict]) -> Iterable[list[dict]]:
    page, used = [], 0
    for record in rows:
        size = len(json.dumps(record, ensure_ascii=False, allow_nan=False,
                              separators=(",", ":")).encode("utf-8")) + 1
        if size > BODY_BUDGET_BYTES:
            raise ValueError("One SQLite row exceeds the native import request limit")
        if page and (len(page) >= INSERT_PAGE_SIZE or used + size > BODY_BUDGET_BYTES):
            yield page
            page, used = [], 0
        page.append(record)
        used += size
    if page:
        yield page


def _decoded_values(table: TableSpec, row: dict, preserve_missing: bool) -> tuple:
    rowid = row.get(ROWID)
    if rowid is not None and type(rowid) is not int:
        raise ValueError(f"Invalid stored SQLite rowid: {table.name}")
    blobs = set(row.get(BLOB_COLUMNS) or ())
    if not blobs.issubset("vv_id" if column == "id" else column for column in table.columns):
        raise ValueError(f"Invalid stored SQLite blob columns: {table.name}")
    values = []
    for column in table.columns:
        field = "vv_id" if column == "id" else column
        value = row.get(field, MISSING if preserve_missing and rowid is None else None)
        if field in blobs:
            if not isinstance(value, str):
                raise ValueError(f"Invalid stored SQLite blob: {table.name}.{column}")
            value = b64decode(value, validate=True)
        elif value is not MISSING and type(value) not in (type(None), int, float, str):
            raise ValueError(f"Invalid stored SQLite value: {table.name}.{column}")
        values.append(value)
    return rowid, tuple(values)


def iter_surreal_rows(database, table: TableSpec, *, preserve_missing: bool = False) -> Iterable[tuple]:
    """Read each native row once and reconcile the scan with the physical table count."""
    count = 0
    for page in _native_pages(database, table.name):
        count += len(page)
        for row in page:
            yield _decoded_values(table, row, preserve_missing)
    if count != _count(database, table.name):
        raise ValueError(f"Incomplete native row scan: {table.name}")


def _verify_table(database, conn: sqlite3.Connection, table: TableSpec, count: int) -> None:
    verified = 0
    for page in _native_pages(database, table.name):
        decoded = [_decoded_values(table, row, False) for row in page]
        rowids = [rowid for rowid, _ in decoded]
        keys = ",".join("?" for _ in rowids)
        expected = {
            rowid: tuple(values) for rowid, *values in conn.execute(
                f'SELECT rowid,* FROM "{table.name}" WHERE rowid IN ({keys})', rowids,
            )
        }
        if len(expected) != len(page):
            raise ValueError(f"Native rows do not match SQLite row identities: {table.name}")
        for row, (rowid, values) in zip(page, decoded, strict=True):
            source = expected[rowid]
            key = _record_key(table, dict(zip(table.columns, source, strict=True)), rowid)
            expected_uuid = CANONICAL_UUID.fullmatch(key) is not None
            if row["vv_transfer_key"] != key or row["vv_transfer_uuid"] is not expected_uuid:
                raise ValueError(f"Native record identity differs: {table.name}, rowid {rowid}")
            for column, before, after in zip(table.columns, source, values, strict=True):
                if not _same_value(before, after):
                    raise ValueError(f"SQLite value differs: {table.name}.{column}, rowid {rowid}")
        verified += len(page)
    if verified != count or _count(database, table.name) != count:
        raise ValueError(f"SQLite and SurrealDB row counts differ: {table.name}")


def read_manifest(database) -> dict:
    manifest, = database.query(f"SELECT * FROM ONLY {MANIFEST}")
    if not isinstance(manifest, dict) or manifest.get("status") != "complete":
        raise ValueError("The full native migration is incomplete")
    if manifest.get("format_version") != FORMAT_VERSION or manifest.get("exact_verified") is not True:
        raise ValueError("Unsupported full native migration format")
    counts = manifest.get("counts")
    if not isinstance(counts, dict) or len(counts) != SQLITE_TABLE_COUNT or any(
        type(count) is not int or count < 0 for count in counts.values()
    ) or manifest.get("table_count") != len(counts) or manifest.get("row_count") != sum(counts.values()):
        raise ValueError("Invalid full native migration counts")
    return manifest


def import_full_backup(database, source: Path, trial_root: Path, *,
                       on_table: Callable[[str, int], None] | None = None) -> dict:
    """Stage all tables and independently compare all native rows before allowing startup."""
    root = isolated_root(trial_root)
    source = require_contained_file(source, root)
    require_owned_database(database, root)
    return import_verified_backup(database, source, on_table=on_table)


def import_verified_backup(database, source: Path, *,
                           on_table: Callable[[str, int], None] | None = None,
                           resume: bool = False) -> dict:
    """Import an immutable backup into a destination already owned by the caller."""
    if any(source.with_name(source.name + suffix).exists() for suffix in ("-wal", "-shm", "-journal")):
        raise ValueError("Full transfer requires a verified snapshot without SQLite sidecars")
    info, = database.query("INFO FOR DB")
    present_tables = set(info.get("tables") or {})
    if present_tables and not resume:
        raise ValueError("Full transfer requires a fresh SurrealDB namespace")
    digest = sha256_file(source)
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro&immutable=1", uri=True)) as conn:
        layout = read_layout(conn)
        tables = {table.name for table in layout.tables}
        if (layout.user_version != SQLITE_SCHEMA_VERSION or len(tables) != SQLITE_TABLE_COUNT
                or not set(KEYS).issubset(tables)):
            raise ValueError("Use a snapshot migrated to the supported SQLite schema")
        if conn.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
            raise ValueError("SQLite snapshot failed quick_check")
        if conn.execute("PRAGMA foreign_key_check").fetchone() is not None:
            raise ValueError("SQLite snapshot has invalid foreign keys")
        manifest = {
            "status": "staging", "exact_verified": False,
            "format_version": FORMAT_VERSION, "source_sha256": digest,
            "user_version": layout.user_version, "application_id": layout.application_id,
            "encoding": layout.encoding, "schema": layout.schema,
            "sqlite_sequence": dict(layout.sequence),
        }
        counts, active_table, active_rowid = {}, None, None
        if present_tables:
            existing, = database.query(f"SELECT * FROM ONLY {MANIFEST}")
            if (not isinstance(existing, dict) or existing.get("source_sha256") != digest
                    or existing.get("format_version") != FORMAT_VERSION
                    or existing.get("user_version") != layout.user_version):
                raise ValueError("Native staging does not belong to the retained SQLite snapshot")
            if existing.get("status") == "complete":
                return read_manifest(database)
            if (existing.get("status") != "staging" or existing.get("exact_verified") is not False
                    or present_tables - tables - {"vv_migration"}):
                raise ValueError("Native staging is not resumable")
            counts = existing.get("staged_counts", {})
            active_table, active_rowid = existing.get("active_table"), existing.get("active_rowid")
            names = [table.name for table in layout.tables]
            if (not isinstance(counts, dict) or set(counts) != set(names[:len(counts)])
                    or any(type(count) is not int or count < 0 for count in counts.values())
                    or (active_table is None) != (active_rowid is None)
                    or active_table is not None and (type(active_rowid) is not int
                        or len(counts) == len(names) or active_table != names[len(counts)])):
                raise ValueError("Invalid native migration checkpoint")
        else:
            database.query(f"CREATE {MANIFEST} CONTENT $manifest RETURN NONE", {"manifest": manifest})
        for table in layout.tables:
            if table.name in counts:
                continue
            database.query(f"DEFINE TABLE IF NOT EXISTS {table.name} SCHEMALESS")
            if table.name == "media_provider_metadata_observation":
                database.query("DEFINE INDEX IF NOT EXISTS idx_vv_provider_metadata_observation_source "
                               "ON media_provider_metadata_observation FIELDS service,media_id;")
            count, = conn.execute(f'SELECT count(*) FROM "{table.name}"').fetchone()
            if table.name == active_table:
                rows = conn.execute(f'SELECT rowid,* FROM "{table.name}" WHERE rowid>? ORDER BY rowid',
                                    (active_rowid,))
            else:
                rows = conn.execute(f'SELECT rowid,* FROM "{table.name}" ORDER BY rowid')
            records = (_transport_record(_surreal_record(table, row)) for row in rows)
            for page in _insert_pages(records):
                _insert_native_page(database, table, page, checkpoint=resume)
            _verify_table(database, conn, table, count)
            counts[table.name] = count
            if resume:
                database.query(f"""UPDATE {MANIFEST} SET staged_counts=$counts,
                    active_table=NONE, active_rowid=NONE RETURN NONE""", {"counts": counts})
            if on_table is not None:
                on_table(table.name, count)
        database.query("".join(
            f"DEFINE INDEX IF NOT EXISTS {name} ON {table} FIELDS {fields};"
            for name, table, fields in (*INDEXES, *EXTRA_INDEXES)
        ))
        if sha256_file(source) != digest:
            raise ValueError("SQLite snapshot changed during transfer")
        database.query(f"""
            BEGIN TRANSACTION;
            UPDATE {MANIFEST}
            SET status='complete', exact_verified=true, counts=$counts,
                table_count=$table_count, row_count=$row_count,
                staged_counts=NONE, active_table=NONE, active_rowid=NONE
            WHERE status='staging' AND source_sha256=$source_sha256 RETURN NONE;
            COMMIT TRANSACTION;
        """, {"counts": counts, "table_count": len(counts), "row_count": sum(counts.values()),
              "source_sha256": digest})
    return read_manifest(database)
