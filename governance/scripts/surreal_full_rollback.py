"""Replay a stopped VoxVulgi SurrealDB rehearsal into a new SQLite file."""

import base64
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import tempfile

from surreal_full_transfer import (
    MISSING,
    isolated_root,
    iter_surreal_rows,
    read_layout,
    read_manifest,
    require_contained_file,
    require_owned_database,
    sha256_file,
)


EXPECTED = 'temp."vv_rollback_expected"'
ROWID = '"vv_rollback_rowid"'
MAX_ROWID = (1 << 63) - 1


def _quote(name):
    return '"' + name.replace('"', '""') + '"'


def _same_columns(columns, left, right):
    return " AND ".join(
        f"{left}.{col} COLLATE BINARY IS {right}.{col} AND "
        f"typeof({left}.{col}) = typeof({right}.{col})"
        for col in columns
    )


def _ordered_columns(columns, alias=None):
    prefix = f"{alias}." if alias else ""
    return ", ".join(f"{prefix}{col} COLLATE BINARY" for col in columns)


def _row_digest(rows):
    def blob(value):
        if isinstance(value, bytes):
            return {"bytes": base64.b64encode(value).decode("ascii")}
        raise TypeError(f"Unsupported SQLite value type: {type(value).__name__}")

    digest = hashlib.sha256()
    count = 0
    for row in rows:
        encoded = json.dumps(tuple(row), separators=(",", ":"), allow_nan=False, default=blob)
        digest.update(encoded.encode("ascii"))
        digest.update(b"\n")
        count += 1
    return {"count": count, "sha256": digest.hexdigest()}


def _default_values(conn, table):
    definitions = {row[1]: row[4] for row in conn.execute(f"PRAGMA main.table_xinfo({table})")}
    return {
        column: conn.execute(f"SELECT {definition}").fetchone()[0] if definition is not None else None
        for column, definition in definitions.items()
    }


def _assign_rowids(conn, spec, table, keys):
    if spec.rowid_alias:
        key = keys[0]
        if conn.execute(
            f"SELECT 1 FROM {EXPECTED} WHERE typeof({key}) != 'integer' OR "
            f"({ROWID} IS NOT NULL AND {ROWID} != {key}) LIMIT 1"
        ).fetchone():
            raise ValueError(f"SQLite integer key and rowid differ for {spec.name}")
        conn.execute(f"UPDATE {EXPECTED} SET {ROWID}={key} WHERE {ROWID} IS NULL")
        return

    key_match = _same_columns(keys, "actual", "wanted")
    nonnull_key = " AND ".join(f"wanted.{key} IS NOT NULL" for key in keys)
    conn.execute(
        f"UPDATE {EXPECTED} AS wanted SET {ROWID}=(SELECT actual.rowid FROM main.{table} AS actual "
        f"WHERE {key_match}) WHERE {ROWID} IS NULL AND {nonnull_key}"
    )
    original_max = conn.execute(f"SELECT max(rowid) FROM main.{table}").fetchone()[0]
    imported_max = conn.execute(f"SELECT max({ROWID}) FROM {EXPECTED}").fetchone()[0]
    floor = max(0, original_max or 0, imported_max or 0)
    pending = conn.execute(f"SELECT count(*) FROM {EXPECTED} WHERE {ROWID} IS NULL").fetchone()[0]
    if floor + pending > MAX_ROWID:
        raise ValueError(f"SQLite rowid space exhausted for {spec.name}")
    if pending:
        order = _ordered_columns(keys)
        conn.execute(
            f"WITH assigned AS MATERIALIZED (SELECT rowid AS stage_id, "
            f"? + row_number() OVER (ORDER BY {order}, rowid) AS next_id FROM {EXPECTED} WHERE {ROWID} IS NULL) "
            f"UPDATE {EXPECTED} AS target SET {ROWID}=assigned.next_id FROM assigned "
            "WHERE target.rowid=assigned.stage_id",
            (floor,),
        )


def _replay_table(conn, database, spec):
    table = _quote(spec.name)
    columns = [_quote(name) for name in spec.columns]
    keys = [_quote(name) for name in spec.primary_key]
    rowid = _quote(spec.rowid_alias or "rowid")
    if "vv_rollback_rowid" in {name.lower() for name in spec.columns} or not keys:
        raise ValueError(f"Unsupported SQLite rollback schema for {spec.name}")

    select_fields = ", ".join([f"{rowid} AS {ROWID}"] + columns)
    conn.execute(f"CREATE TEMP TABLE vv_rollback_expected AS SELECT {select_fields} FROM main.{table} WHERE 0")
    placeholders = ", ".join("?" for _ in range(len(columns) + 1))

    def expected_rows():
        defaults = None
        for native_rowid, values in iter_surreal_rows(database, spec, preserve_missing=True):
            if len(values) != len(columns) or (native_rowid is not None and type(native_rowid) is not int):
                raise ValueError(f"Native rollback row shape differs for {spec.name}")
            if any(value is MISSING for value in values):
                if defaults is None:
                    defaults = _default_values(conn, table)
                values = tuple(defaults[key] if value is MISSING else value for key, value in zip(spec.columns, values))
            yield (native_rowid,) + tuple(values)

    try:
        conn.executemany(f"INSERT INTO {EXPECTED} VALUES ({placeholders})", expected_rows())
        _assign_rowids(conn, spec, table, keys)
        conn.execute(f"CREATE UNIQUE INDEX temp.vv_rollback_rowid_index ON vv_rollback_expected ({ROWID})")

        match_key = f"actual.{rowid} IS wanted.{ROWID}"
        match_values = _same_columns(columns, "actual", "wanted")
        changed = conn.execute(
            f"DELETE FROM main.{table} AS actual WHERE NOT EXISTS (SELECT 1 FROM {EXPECTED} AS wanted "
            f"WHERE {match_key} AND {match_values})"
        ).rowcount
        into = ", ".join(columns if spec.rowid_alias else [rowid] + columns)
        selected = ", ".join(f"wanted.{col}" for col in (columns if spec.rowid_alias else [ROWID] + columns))
        inserted = conn.execute(
            f"INSERT INTO main.{table} ({into}) SELECT {selected} FROM {EXPECTED} AS wanted "
            f"WHERE NOT EXISTS (SELECT 1 FROM main.{table} AS actual WHERE {match_key}) "
            f"ORDER BY wanted.{ROWID}"
        ).rowcount
        wanted = ", ".join(f"wanted.{col}" for col in [ROWID] + columns)
        proof = _row_digest(conn.execute(
            f"SELECT {wanted} FROM {EXPECTED} AS wanted ORDER BY wanted.{ROWID}"
        ))
        return {**proof, "deleted_or_replaced": changed, "inserted_or_replaced": inserted}
    finally:
        conn.execute(f"DROP TABLE {EXPECTED}")


def _replay_sequences(conn, layout, manifest):
    original = dict(layout.sequence)
    observed = dict(read_layout(conn).sequence)
    native = manifest.get("sqlite_sequence", {})
    if not isinstance(native, dict) or any(type(value) is not int for value in native.values()):
        raise ValueError("Invalid SQLite sequence in native migration manifest")
    names = original.keys() | observed.keys() | native.keys()
    if names - {table.name for table in layout.tables}:
        raise ValueError("SQLite sequence has an unknown table")
    expected = {}
    for name in sorted(names):
        high_water = max(mapping[name] for mapping in (original, observed, native) if name in mapping)
        if observed.get(name) != high_water:
            if conn.execute("UPDATE sqlite_sequence SET seq=? WHERE name=?", (high_water, name)).rowcount == 0:
                conn.execute("INSERT INTO sqlite_sequence(name,seq) VALUES (?,?)", (name, high_water))
        expected[name] = high_water
    return expected


def _schema_signature(layout):
    return layout.schema, layout.user_version, layout.application_id, layout.encoding


def _verify(staged, layout, expected, sequence):
    with closing(sqlite3.connect(staged.as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA foreign_keys=ON")
        final = read_layout(conn)
        if _schema_signature(final) != _schema_signature(layout) or dict(final.sequence) != sequence:
            raise ValueError("SQLite rollback changed the original schema or sequence")
        for spec in final.tables:
            fields = ", ".join(map(_quote, (spec.rowid_alias or "rowid", *spec.columns)))
            order = _quote(spec.rowid_alias or "rowid")
            actual = _row_digest(conn.execute(f"SELECT {fields} FROM main.{_quote(spec.name)} ORDER BY {order}"))
            if any(actual[key] != expected[spec.name][key] for key in actual):
                raise ValueError(f"SQLite rollback content differs for {spec.name}")
        if conn.execute("PRAGMA foreign_key_check").fetchone() is not None:
            raise ValueError("SQLite rollback failed independent foreign-key verification")
        if conn.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
            raise ValueError("SQLite rollback failed independent quick_check")


def rollback(database, source: Path, destination: Path, trial_root: Path) -> dict:
    """Return every native application table to a fresh SQLite copy after the desktop writer stops."""
    root = isolated_root(trial_root)
    require_owned_database(database, root)
    source = require_contained_file(source, root)
    destination = Path(destination).resolve()
    if not destination.is_relative_to(root) or destination.exists():
        raise ValueError("SQLite rollback destination must be a new file in the rehearsal root")
    if any(source.with_name(source.name + suffix).exists() for suffix in ("-wal", "-shm", "-journal")):
        raise ValueError("SQLite rollback baseline has unverified sidecar files")
    manifest = read_manifest(database)
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd, pending = tempfile.mkstemp(prefix="rollback_", suffix=".partial", dir=destination.parent)
    os.close(fd)
    staged = Path(pending)
    try:
        shutil.copyfile(source, staged)
        if manifest["source_sha256"] != sha256_file(staged):
            raise ValueError("SQLite rollback baseline differs from the imported source")
        with closing(sqlite3.connect(staged, isolation_level=None)) as conn:
            layout = read_layout(conn)
            imported = (tuple(tuple(row) for row in manifest["schema"]), manifest["user_version"],
                        manifest["application_id"], manifest["encoding"])
            if imported != _schema_signature(layout) or set(manifest["counts"]) != {spec.name for spec in layout.tables}:
                raise ValueError("SQLite rollback baseline schema differs from the imported source")
            conn.execute("PRAGMA journal_mode=DELETE")
            conn.execute("PRAGMA synchronous=FULL")
            conn.execute("PRAGMA foreign_keys=OFF")
            conn.setconfig(sqlite3.SQLITE_DBCONFIG_ENABLE_TRIGGER, False)
            conn.execute("BEGIN IMMEDIATE")
            expected = {spec.name: _replay_table(conn, database, spec) for spec in layout.tables}
            sequence = _replay_sequences(conn, layout, manifest)
            conn.execute("COMMIT")
        _verify(staged, layout, expected, sequence)
        os.link(staged, destination)
        return {"source_sha256": manifest["source_sha256"], "tables": expected,
                "sqlite_sequence": sequence, "quick_check": "ok", "foreign_key_check": "ok"}
    finally:
        staged.unlink(missing_ok=True)
