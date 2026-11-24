"""Prepare the verified SurrealDB profile and retain both SQLite recovery files."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import secrets
import shutil
import sqlite3
import stat
import sys
import tempfile
from time import monotonic

# Isolated Python intentionally omits the script directory from sys.path.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from voxvulgi_surreal_full_transfer import (
    SQLITE_SCHEMA_VERSION, SQLITE_TABLE_COUNT, import_verified_backup, read_layout, read_manifest, sha256_file,
)
from voxvulgi_surreal_migration_server import MigrationServer, PIN_SHA256


FORMAT = 1
SIDECARS = ("-wal", "-shm", "-journal")
BACKUP_NAME = "app.sqlite"
LEGACY_NAME = "legacy_app.sqlite"
RECEIPT_NAME = "snapshot_receipt.json"
CREDENTIALS_NAME = "surreal_credentials.json"
ACTIVATION_NAME = "surreal_activation.json"
QUEUE_FLAGS = ("1", "0", "0")
_progress_file = None


def _emit(phase, **details):
    line = json.dumps({"phase": phase, **details}, separators=(",", ":"))
    print(line, flush=True)
    if _progress_file is not None:
        _progress_file.write(line + "\n")
        _progress_file.flush()


def _exists(path):
    return os.path.lexists(path)


def _owned_entry(path, *, directory=False):
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError(f"Migration entry is linked: {path.name}")
    if directory and not stat.S_ISDIR(info.st_mode) or not directory and (
            not stat.S_ISREG(info.st_mode) or info.st_nlink != 1):
        raise ValueError(f"Unexpected migration entry type: {path.name}")
    return path


def _local_path(path, *, directory=False):
    value = os.fspath(path)
    if value.startswith("\\\\?\\") and len(value) > 6 and value[5:7] == ":\\":
        value = value[4:]
    path = Path(value)
    if not path.is_absolute() or len(path.drive) != 2 or path.drive[1] != ":" or path.resolve(strict=True) != path:
        raise ValueError("Migration requires a canonical local Windows path")
    for parent in reversed(path.parents):
        _owned_entry(parent, directory=True)
    return _owned_entry(path, directory=directory)


def _read_json(path):
    _owned_entry(path)
    with path.open("rb") as file:
        body = file.read(65_537)
    if len(body) > 65_536:
        raise ValueError(f"Migration metadata is too large: {path.name}")
    value = json.loads(body)
    if not isinstance(value, dict):
        raise ValueError(f"Invalid migration metadata: {path.name}")
    return value


def _write_once(path, data):
    if _exists(path):
        if _read_json(path) != data:
            raise ValueError(f"Migration metadata already belongs to a different operation: {path.name}")
        return
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", prefix="migration_", suffix=".partial",
                                     dir=path.parent, delete=False) as file:
        pending = Path(file.name)
        json.dump(data, file, separators=(",", ":"))
        file.flush()
        os.fsync(file.fileno())
    try:
        pending.rename(path)
    finally:
        pending.unlink(missing_ok=True)


def _ensure_no_sidecars(path):
    if any(_exists(path.with_name(path.name + suffix)) for suffix in SIDECARS):
        raise ValueError("SQLite migration source must be a closed copy without WAL, SHM, or journal sidecars")


def _inspect_backup(path):
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as conn:
        layout = read_layout(conn)
        if layout.user_version != SQLITE_SCHEMA_VERSION or len(layout.tables) != SQLITE_TABLE_COUNT:
            raise ValueError("SQLite source does not match the supported migration schema")
        if conn.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError("Retained SQLite snapshot failed integrity_check")
        if conn.execute("PRAGMA foreign_key_check").fetchone() is not None:
            raise ValueError("Retained SQLite snapshot has invalid foreign keys")
        counts = {table.name: conn.execute(f'SELECT count(*) FROM "{table.name}"').fetchone()[0]
                  for table in layout.tables}
    return {"snapshot_sha256": sha256_file(path), "snapshot_bytes": path.stat().st_size,
            "schema_version": layout.user_version, "table_count": len(counts), "rows": sum(counts.values()),
            "integrity_check": "ok", "foreign_key_violations": 0, "tables": counts}


def _sqlite_backup(source, pending, *, recover=False):
    if not recover:
        _ensure_no_sidecars(source)
    start = monotonic()
    last_progress = start
    previous = None
    latest = -10

    def progress(status, remaining, pages):
        nonlocal last_progress, previous, latest
        now = monotonic()
        if previous is None or remaining < previous:
            last_progress = now
        previous = remaining
        if now - start >= 900 or now - last_progress > 60:
            raise TimeoutError("SQLite backup stopped making progress")
        percent = 100 * (pages - remaining) // max(pages, 1)
        if percent >= latest + 10:
            _emit("sqlite_backup", percent=percent)
            latest = percent

    with pending.open("xb"):
        pass
    # Recovery is permitted only on detached scratch files. The original and its journal
    # files remain leased and byte-identical until they are archived.
    uri = source.as_uri() + ("?mode=rw" if recover else "?mode=ro&immutable=1")
    with closing(sqlite3.connect(uri, uri=True)) as origin:
        origin.execute("PRAGMA query_only=ON")
        with closing(sqlite3.connect(pending)) as destination:
            origin.backup(destination, pages=512, sleep=0.01, progress=progress)
            if destination.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
                raise ValueError("The retained SQLite snapshot requires a standalone journal mode")
    if not recover:
        _ensure_no_sidecars(source)
    _ensure_no_sidecars(pending)
    with pending.open("rb+") as file:
        os.fsync(file.fileno())


def _source_files(original, archived, *, allow_sidecars):
    files = {}
    for suffix in ("", *SIDECARS):
        members = [path.with_name(path.name + suffix) for path in (original, archived)]
        found = [path for path in members if _exists(path)]
        if len(found) > 1 or (not suffix and not found):
            raise ValueError("Exactly one copy of each SQLite source file is required during migration")
        if found:
            if suffix and not allow_sidecars:
                _ensure_no_sidecars(original)
                _ensure_no_sidecars(archived)
            files[suffix] = _owned_entry(found[0])
    return files


def _source_hashes(files):
    return {suffix: sha256_file(path) for suffix, path in files.items()}


def _open_stage(profile, original, archived, *, allow_sidecars):
    stage = profile / "surreal_migration_stage"
    ownership = "state.json"
    if not _exists(stage):
        if _exists(archived) or any(_exists(profile / name) for name in (
                "surrealkv", RECEIPT_NAME, CREDENTIALS_NAME, ACTIVATION_NAME, "sqlite_backup")):
            raise ValueError("Migration found existing profile outputs without a matching staging owner")
        files = _source_files(original, archived, allow_sidecars=allow_sidecars)
        hashes = _source_hashes(files)
        pending = Path(tempfile.mkdtemp(prefix="surreal_migration_pending_", dir=profile))
        _write_once(pending / ownership, {"format_version": FORMAT, "legacy_sha256": hashes.pop(""),
                                          "sidecar_sha256": hashes})
        _write_once(pending / CREDENTIALS_NAME, {"user": "trial_" + secrets.token_hex(12),
                                                "password": secrets.token_hex(32), "nonce": secrets.token_hex(16)})
        pending.rename(stage)
    _owned_entry(stage, directory=True)
    state = _read_json(stage / ownership)
    if state.get("format_version") != FORMAT:
        raise ValueError("Unsupported native migration staging format")
    files = _source_files(original, archived, allow_sidecars=allow_sidecars)
    hashes = {"": state.get("legacy_sha256"), **state.get("sidecar_sha256", {})}
    if _source_hashes(files) != hashes:
        raise ValueError("The original SQLite copy changed after migration was staged")
    return stage, files, hashes


def _recover_detached_backup(files, pending, stage):
    # Recreate only our scratch files if a previous recovery was interrupted. The WAL
    # or rollback journal is replayed by SQLite on its private copy. SHM is rebuilt.
    scratch = stage / "sqlite_recovery"
    scratch.mkdir(exist_ok=True)
    _owned_entry(scratch, directory=True)
    source = scratch / BACKUP_NAME
    for suffix in ("", *SIDECARS):
        detached = scratch / (BACKUP_NAME + suffix)
        if _exists(detached):
            _owned_entry(detached).unlink()
        if suffix == "-shm" or suffix not in files:
            continue
        with files[suffix].open("rb") as original, detached.open("xb") as file:
            shutil.copyfileobj(original, file, length=1024 * 1024)
    _sqlite_backup(source, pending, recover=True)
    for suffix in ("", *SIDECARS):
        detached = scratch / (BACKUP_NAME + suffix)
        if _exists(detached):
            _owned_entry(detached).unlink()
    scratch.rmdir()


def _retained_backup(files, backup, stage, hashes):
    receipt_path = stage / RECEIPT_NAME
    pending = stage / "sqlite_snapshot_pending.sqlite"
    if not _exists(receipt_path):
        if _exists(backup):
            raise ValueError("Retained SQLite snapshot is missing its ownership receipt")
        if _exists(pending):
            _owned_entry(pending).unlink()
        if len(files) > 1:
            _recover_detached_backup(files, pending, stage)
        else:
            _sqlite_backup(files[""], pending)
        _emit("sqlite_integrity_check")
        receipt = _inspect_backup(pending)
        if _source_hashes(files) != hashes:
            raise ValueError("The original SQLite copy changed while creating its snapshot")
        _write_once(receipt_path, receipt)
    else:
        receipt = _read_json(receipt_path)
    candidate = backup if _exists(backup) else pending
    _ensure_no_sidecars(candidate)
    if sha256_file(_owned_entry(candidate)) != receipt.get("snapshot_sha256"):
        raise ValueError("Retained SQLite snapshot does not match its verification receipt")
    if candidate == pending:
        pending.rename(backup)
    backup.chmod(stat.S_IREAD)
    return receipt


def _hold_native_queue(database, nonce):
    database.query("DEFINE TABLE IF NOT EXISTS trial_profile SCHEMALESS;")
    owner, = database.query("SELECT VALUE nonce FROM ONLY trial_profile:owner;")
    if owner is not None and owner != nonce:
        raise ValueError("Native migration namespace belongs to a different profile")
    database.query("""BEGIN TRANSACTION;
        UPSERT trial_profile:owner SET nonce=$nonce RETURN NONE;
        UPSERT meta:jobs_queue_paused SET key='jobs_queue_paused', value='1' RETURN NONE;
        UPSERT meta:surreal_desktop_dispatch_allowed SET key='surreal_desktop_dispatch_allowed', value='0' RETURN NONE;
        UPSERT meta:surreal_desktop_queue_initialized SET key='surreal_desktop_queue_initialized', value='0' RETURN NONE;
        COMMIT TRANSACTION;""", {"nonce": nonce})
    canonical_owner, = database.query("SELECT VALUE nonce FROM ONLY trial_profile:owner;")
    flags, = database.query("""RETURN [meta:jobs_queue_paused.value, meta:surreal_desktop_dispatch_allowed.value,
                                       meta:surreal_desktop_queue_initialized.value];""")
    if canonical_owner != nonce or tuple(flags) != QUEUE_FLAGS:
        raise ValueError("Native owner or initial queue hold was not stored")


def _verify_store_tree(path):
    _owned_entry(path, directory=True)
    for child in path.iterdir():
        if stat.S_ISDIR(child.lstat().st_mode):
            _verify_store_tree(child)
        else:
            _owned_entry(child)


def activate(profile, cli, *, allow_sidecars=False):
    profile = _local_path(profile, directory=True)
    cli = _local_path(cli)
    if sha256_file(cli) != PIN_SHA256:
        raise ValueError("SurrealDB executable does not match the pinned runtime")
    original = _owned_entry(profile / "db", directory=True) / BACKUP_NAME
    backup_dir = profile / "sqlite_backup"
    archived = backup_dir / LEGACY_NAME
    marker = profile / ACTIVATION_NAME
    stage, files, hashes = _open_stage(profile, original, archived, allow_sidecars=allow_sidecars)
    backup_dir.mkdir(exist_ok=True)
    _owned_entry(backup_dir, directory=True)
    credentials = _read_json(stage / CREDENTIALS_NAME)
    backup = backup_dir / BACKUP_NAME
    receipt = _retained_backup(files, backup, stage, hashes)
    activation = {"format_version": FORMAT, "status": "ready", "snapshot_sha256": receipt["snapshot_sha256"]}
    final_store = profile / "surrealkv"
    staged_store = stage / "surrealkv"
    if _exists(marker):
        _owned_entry(final_store, directory=True)
        if (_read_json(marker) != activation or any(path.parent != backup_dir for path in files.values()) or _exists(staged_store)
                or _read_json(profile / RECEIPT_NAME) != receipt
                or _read_json(profile / CREDENTIALS_NAME) != credentials):
            raise ValueError("Existing native activation does not match the retained migration files")
        _emit("already_activated", rows=receipt["rows"], table_count=receipt["table_count"])
        return
    if _exists(final_store) and (_exists(staged_store) or not _exists(stage / "verified_store.json")):
        raise ValueError("Found an existing native datastore without a verified staged promotion")
    storage = final_store if _exists(final_store) else staged_store
    if _exists(storage):
        _verify_store_tree(storage)
    temporary = stage / "surreal_temporary"
    temporary.mkdir(exist_ok=True)
    _verify_store_tree(temporary)
    _emit("native_store_open")
    with MigrationServer(cli, storage, temporary, credentials) as database:
        import_verified_backup(database, backup, resume=True,
                               on_table=lambda name, rows: _emit("native_table_verified", table=name, rows=rows))
        manifest = read_manifest(database)
        if manifest["source_sha256"] != receipt["snapshot_sha256"] or manifest["counts"] != receipt["tables"]:
            raise ValueError("Native migration manifest differs from the independent SQLite snapshot")
        _hold_native_queue(database, credentials["nonce"])
    _write_once(stage / "verified_store.json", activation)
    _write_once(profile / RECEIPT_NAME, receipt)
    _write_once(profile / CREDENTIALS_NAME, credentials)
    if storage == staged_store:
        staged_store.rename(final_store)
    if _source_files(original, archived, allow_sidecars=allow_sidecars) != files or _source_hashes(files) != hashes:
        raise ValueError("The original SQLite files changed before archive promotion")
    for suffix in (*SIDECARS, ""):
        if suffix not in files:
            continue
        destination = archived.with_name(archived.name + suffix)
        if files[suffix] != destination:
            files[suffix].rename(destination)
    archived_files = _source_files(original, archived, allow_sidecars=allow_sidecars)
    if any(path.parent != backup_dir for path in archived_files.values()) or _source_hashes(archived_files) != hashes:
        raise ValueError("Archived original SQLite files do not match the source")
    _write_once(marker, activation)
    _emit("activated", rows=receipt["rows"], table_count=receipt["table_count"])


def main():
    global _progress_file
    parser = argparse.ArgumentParser()
    parser.add_argument("--profile", required=True, type=Path)
    parser.add_argument("--surreal-cli", required=True, type=Path)
    parser.add_argument("--installed-migration", action="store_true")
    arguments = parser.parse_args()
    try:
        progress = Path(__file__).resolve().with_name("progress.jsonl")
        with progress.open("x", encoding="utf-8") as _progress_file:
            activate(arguments.profile, arguments.surreal_cli, allow_sidecars=arguments.installed_migration)
        _progress_file = None
    except (OSError, RuntimeError, ValueError, sqlite3.Error) as error:
        print(f"SurrealDB first-launch migration: {error}", file=sys.stderr, flush=True)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
