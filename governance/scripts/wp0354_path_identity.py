"""WP-0354-MT-02: read-only path-identity manifest and comparator for the VoxVulgi library.

Modes
  copy-store  Copy a stopped profile's SurrealDB store to a work directory (source opened read-only).
  snapshot    Export every path-bearing value from a SurrealDB store COPY plus the two root config files.
  compare     Diff two snapshot directories; exit 1 on any difference.
  self-test   Synthetic checks; no server, no profile.

Safety contract
  - Never writes to the profile, the NAS or any media. The only writes are below --out / --dest.
  - The owned server is only ever started on a store directory outside the installed profile.
  - Only SELECT / INFO statements are sent. Media probes are os.stat with a bounded wait.
  - Credential values are never printed or stored.

Stdlib only. Windows is the supported platform for copy-store and --serve-copy.
"""

import argparse
import csv
import ctypes
from ctypes import wintypes
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
from time import monotonic, sleep, strftime
from urllib.parse import urlparse
from uuid import UUID

FORMAT_VERSION = 1
NAMESPACE = "voxvulgi_trial"
DATABASE = "copy"
PROFILE_DIR_NAME = "com.voxvulgi.voxvulgi"
CONFIG_FILES = ("config/root_aliases.json", "config/feature_storage_roots.json")
BLOCKING_PROCESSES = ("desktop.exe", "surreal.exe")
PAGE_SIZE = 500
MANIFEST_NAME = "manifest.jsonl"
SUMMARY_NAME = "snapshot.json"

# Fields captured verbatim whatever their shape (relative, empty or null included).
# Source references are in the WP-0354-MT-02 proof summary.
DECLARED_FIELDS = {
    "library_item": ("media_path", "thumbnail_path", "source_uri"),
    "library_removal_history": ("media_path",),
    "subtitle_track": ("path",),
    "item_speaker": ("tts_voice_profile_path",),
    "voice_template_speaker": ("tts_voice_profile_path",),
    "voice_template_reference": ("path",),
    "voice_library_profile": ("tts_voice_profile_path",),
    "voice_library_reference": ("path",),
    "youtube_subscription": ("output_dir_override", "folder_map"),
    "instagram_subscription": ("output_dir_override", "folder_map"),
    "tiktok_subscription": ("output_dir_override", "folder_map"),
    "image_subscription": ("output_dir_override",),
    "video_library": ("root_path",),
    "localization_workspace_item": ("selection_path",),
    "job": ("logs_path",),
    "job_attempt": ("logs_path",),
    "media_availability_observation": ("path",),
    "media_file_digest_cache": ("path",),
    "media_cleanup_run": ("quarantine_root",),
    "media_cleanup_file": ("path",),
    "media_cleanup_group": ("keeper_path",),
    "media_cleanup_action": ("source_path", "keeper_path", "quarantine_path"),
    "media_cleanup_reconciliation_candidate": ("physical_path", "library_path"),
    "media_import_evidence": ("source_path_snapshot",),
    "media_import_enrichment_checkpoint": ("source_path",),
    "localization_preview_publication": ("artifact_path", "staging_path"),
    "provider_install_lineage": ("stage_root",),
    "youtube_archive_merge_intent": ("target_archive_path",),
    "library_transfer_run": ("run_dir",),
    "trial_worker_ticket": ("copied_destination_sha256",),
}
# Leaf keys captured wherever they occur inside nested values or JSON strings, whatever their shape.
DECLARED_KEYS = frozenset((
    "output_dir", "output_subdir", "output_dir_override", "requested_dir", "actual_dir", "folder_map",
    "output_path_template", "filename_template", "media_path", "source_media_path",
    "original_media_path", "source_library_media_path", "tts_voice_profile_path", "run_dir",
    "root_path", "params_sha256", "copied_destination_sha256",
))
ABSOLUTE = re.compile(r"^(?:[A-Za-z]:[\\/]|\\\\[^\\]|//[^/])")
VERBATIM_UNC = re.compile(r"^\\\\\?\\UNC\\", re.IGNORECASE)


# ---------------------------------------------------------------- path shape helpers

def path_shape(value):
    if value is None:
        return "null"
    if not isinstance(value, str):
        return "non_string"
    if value == "":
        return "empty"
    if VERBATIM_UNC.match(value):
        return "verbatim_unc"
    if re.match(r"^\\\\\?\\[A-Za-z]:\\", value):
        return "verbatim_drive"
    if value.startswith("\\\\?\\"):
        return "verbatim_other"
    if value.startswith("\\\\.\\"):
        return "device"
    if value.startswith("\\\\"):
        return "unc"
    if value.startswith("//"):
        return "unc_forward_slash"
    if re.match(r"^[A-Za-z]:\\", value):
        return "drive"
    if re.match(r"^[A-Za-z]:/", value):
        return "drive_forward_slash"
    return "relative_or_other"


def path_root(value):
    """Exact-case storage root as stored: `\\\\server\\share`, `\\\\?\\UNC\\server\\share`, `Z:\\` ..."""
    shape = path_shape(value)
    if shape == "verbatim_unc":
        parts = value[8:].split("\\")
        return value[:8] + "\\".join(parts[:2])
    if shape == "verbatim_drive":
        return value[:7]
    if shape == "unc":
        return "\\\\" + "\\".join(value[2:].split("\\")[:2])
    if shape == "unc_forward_slash":
        return "//" + "/".join(value[2:].split("/")[:2])
    if shape in ("drive", "drive_forward_slash"):
        return value[:3]
    return None


def normal_components(value):
    """Mirror of the engine's root_components: plain, backslash, no verbatim prefix."""
    text = value.strip().replace("/", "\\")
    if VERBATIM_UNC.match(text):
        text = "\\\\" + text[8:]
    elif text.startswith("\\\\?\\"):
        text = text[4:]
    lead = "\\\\" if text.startswith("\\\\") else ""
    return lead, [part for part in text[len(lead):].split("\\") if part not in ("", ".")]


def plain_root_key(value):
    """Lower-case storage root with verbatim prefixes removed: equal keys are the same storage."""
    root = path_root(value)
    if root is None:
        return None
    lead, parts = normal_components(root)
    return (lead + "\\".join(parts)).lower()


def resolve_alias(value, aliases):
    lead, parts = normal_components(value)
    for alias in aliases:
        if alias.get("status") != "active":
            continue
        from_lead, from_parts = normal_components(alias.get("from_root", ""))
        if lead != from_lead or len(parts) < len(from_parts) or not from_parts:
            continue
        if [part.lower() for part in parts[:len(from_parts)]] != [part.lower() for part in from_parts]:
            continue
        target = alias.get("to_root", "")
        separator = "\\" if "\\" in target else "/"
        rest = parts[len(from_parts):]
        return target.rstrip("\\/") + (separator + separator.join(rest) if rest else ""), alias.get("id")
    return None, None


# ---------------------------------------------------------------- extraction

def _walk(value, table, record, field, declared, out, depth=0):
    if isinstance(value, dict):
        for key in value:
            child = f"{field}.{key}" if field else str(key)
            _walk(value[key], table, record, child, key in DECLARED_KEYS, out, depth + 1)
        return
    if isinstance(value, list):
        for index, item in enumerate(value):
            _walk(item, table, record, f"{field}[{index}]", declared, out, depth + 1)
        return
    if isinstance(value, str):
        text = value.lstrip()
        if depth < 12 and text[:1] in ("{", "[") and len(value) > 1:
            try:
                parsed = json.loads(value)
            except ValueError:
                parsed = None
            if isinstance(parsed, (dict, list)):
                _walk(parsed, table, record, field + "#", False, out, depth + 1)
                if not declared:
                    return
        if declared or (len(value) <= 4096 and "\n" not in value and ABSOLUTE.match(value)):
            out.append({"t": table, "id": record, "f": field, "v": value, "d": bool(declared)})
        return
    if declared and value is None:
        out.append({"t": table, "id": record, "f": field, "v": None, "d": True})


def extract_row(table, row, out):
    record = row["id"] if isinstance(row.get("id"), str) else json.dumps(row.get("id"), sort_keys=True)
    declared_fields = DECLARED_FIELDS.get(table, ())
    for field in declared_fields:
        if field not in row:
            out.append({"t": table, "id": record, "f": field, "v": None, "d": True})
    for field, value in row.items():
        if field == "id":
            continue
        _walk(value, table, record, field, field in declared_fields or field in DECLARED_KEYS, out)


def entry_line(entry):
    return json.dumps(entry, ensure_ascii=True, sort_keys=True, separators=(",", ":"))


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


# ---------------------------------------------------------------- SurrealDB client (read-only statements)

class Store:
    def __init__(self, endpoint, credentials_file=None):
        parsed = urlparse(endpoint)
        if parsed.scheme != "http" or parsed.hostname not in ("127.0.0.1", "localhost", "::1"):
            raise SystemExit("Refusing a non-loopback SurrealDB endpoint")
        self.host, self.port = parsed.hostname, parsed.port
        self.connection = None
        self.token = None
        if credentials_file:
            secret = json.loads(Path(credentials_file).read_text(encoding="utf-8"))
            self.token = self._rpc("signin", [{"user": secret["user"], "pass": secret["password"]}])
            del secret

    def _rpc(self, method, params):
        headers = {"Accept": "application/json", "Content-Type": "application/json",
                   "Surreal-NS": NAMESPACE, "Surreal-DB": DATABASE}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        body = json.dumps({"id": 1, "method": method, "params": params}, separators=(",", ":")).encode()
        for attempt in (1, 2):
            try:
                if self.connection is None:
                    self.connection = http.client.HTTPConnection(self.host, self.port, timeout=600)
                self.connection.request("POST", "/rpc", body, headers)
                response = self.connection.getresponse()
                payload = json.loads(response.read())
                break
            except (OSError, http.client.HTTPException):
                self.connection = None
                if attempt == 2:
                    raise
        if response.status != 200 or "error" in payload:
            detail = payload.get("error", {}).get("message", "") if isinstance(payload, dict) else ""
            raise RuntimeError(f"SurrealDB {method} failed (HTTP {response.status}) {detail}"
                               if method != "signin" else "SurrealDB sign-in failed")
        return payload["result"]

    def query(self, sql, params=None):
        head = sql.lstrip().split(None, 1)[0].upper()
        if head not in ("SELECT", "INFO", "RETURN"):
            raise RuntimeError("Only read statements are allowed")
        statements = self._rpc("query", [sql, params or {}])
        for statement in statements:
            if statement["status"] != "OK":
                raise RuntimeError(f"SurrealDB rejected a read: {statement.get('result')}")
        return [statement["result"] for statement in statements]

    def tables(self):
        info, = self.query("INFO FOR DB")
        return sorted(info["tables"])

    def count(self, table):
        rows, = self.query(f"SELECT count() AS total FROM `{table}` GROUP ALL")
        return rows[0]["total"] if rows else 0

    def pages(self, table):
        """Ordered key-range paging; the same cursor contract as voxvulgi_surreal_transfer_schema."""
        cursor = None
        fields = ("*, record::id(id) AS vv_pi_key, type::is_uuid(record::id(id)) AS vv_pi_uuid, "
                  "type::is_string(record::id(id)) AS vv_pi_string, type::is_int(record::id(id)) AS vv_pi_int")
        while True:
            target = f"`{table}`" if cursor is None else f"`{table}`:{cursor}>.."
            rows, = self.query(f"SELECT {fields} FROM {target} LIMIT {PAGE_SIZE}")
            if not rows:
                return
            last = rows[-1]
            key = last["vv_pi_key"]
            if last["vv_pi_uuid"]:
                cursor = f"u'{UUID(key)}'"
            elif last["vv_pi_string"]:
                cursor = "`" + key.replace("\\", "\\\\").replace("`", "\\`") + "`"
            elif last["vv_pi_int"]:
                cursor = str(int(key))
            else:
                raise RuntimeError(f"Unsupported record key type in {table}; refusing a partial scan")
            for row in rows:
                for name in ("vv_pi_key", "vv_pi_uuid", "vv_pi_string", "vv_pi_int"):
                    row.pop(name, None)
            yield rows


# ---------------------------------------------------------------- owned server on a store COPY

def installed_profiles():
    found = []
    for variable in ("APPDATA", "LOCALAPPDATA"):
        base = os.environ.get(variable)
        if base:
            found.append(os.path.normcase(os.path.realpath(os.path.join(base, PROFILE_DIR_NAME))))
    return found


def require_outside_profile(path):
    resolved = os.path.normcase(os.path.realpath(path))
    for profile in installed_profiles():
        if resolved == profile or resolved.startswith(profile + os.sep) or profile.startswith(resolved + os.sep):
            raise SystemExit(f"Refusing to operate on a path that overlaps the installed profile: {path}")
    return Path(os.path.realpath(path))


def running_blockers():
    listing = subprocess.run(["tasklist", "/FO", "CSV", "/NH"], capture_output=True, text=True, check=True).stdout
    return sorted((row[0], row[1]) for row in csv.reader(io.StringIO(listing))
                  if len(row) > 1 and row[0].lower() in BLOCKING_PROCESSES)


class OwnedServer:
    def __init__(self, cli, store_copy, log_dir):
        self.cli = Path(cli)
        self.store = require_outside_profile(store_copy)
        if not (self.store / "manifest").is_dir():
            raise SystemExit("The store copy has no manifest directory")
        self.log_dir = Path(log_dir)
        self.process = None
        self.endpoint = None

    def __enter__(self):
        temporary = self.store.parent / "surreal_temporary"
        temporary.mkdir(exist_ok=True)
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        env = {key: value for key, value in os.environ.items() if not key.upper().startswith("SURREAL_")}
        self.log = open(self.log_dir / "surreal_server.log", "ab")
        # Same console contract as voxvulgi_surreal_migration_server: an own hidden console so the
        # server can be stopped with CTRL+C and flush its store instead of being killed.
        ctypes.WinDLL("kernel32").SetConsoleCtrlHandler(None, False)
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = subprocess.SW_HIDE
        self.process = subprocess.Popen(
            [str(self.cli), "start", f"surrealkv:{self.store.name}", f"--bind=127.0.0.1:{port}",
             f"--default-namespace={NAMESPACE}", f"--default-database={DATABASE}",
             f"--temporary-directory={temporary}", "--unauthenticated", "--deny-net", "--log=warn"],
            cwd=self.store.parent, env=env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log,
            startupinfo=startup, creationflags=subprocess.CREATE_NEW_CONSOLE,
        )
        self.endpoint = f"http://127.0.0.1:{port}"
        deadline = monotonic() + 180
        while monotonic() < deadline:
            if self.process.poll() is not None:
                raise SystemExit(f"The owned SurrealDB server exited with {self.process.returncode}; see surreal_server.log")
            try:
                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                connection.request("GET", "/health")
                if connection.getresponse().status == 200:
                    return self
            except OSError:
                pass
            sleep(0.5)
        self.__exit__(None, None, None)
        raise SystemExit("The owned SurrealDB server did not become healthy in 180 s")

    def __exit__(self, *_):
        if self.process and self.process.poll() is None:
            try:
                helper = subprocess.run(
                    [sys.executable, "-I", "-B", str(Path(__file__).resolve()), "signal-owned", str(self.process.pid)],
                    creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
                if helper.returncode != 0:
                    raise OSError("console signal helper failed")
                self.process.wait(timeout=180)
                self.stop = "graceful"
            except (OSError, subprocess.TimeoutExpired):
                self.process.kill()  # only ever the server this script started
                self.process.wait(timeout=30)
                self.stop = "killed_after_failed_graceful_stop"
        self.log.close()
        print(f"owned server pid {self.process.pid} stopped ({getattr(self, 'stop', 'already exited')}), "
              f"exit code {self.process.returncode}")


def signal_owned_console(pid):
    """Runs in a helper process: join the owned server's private console and send CTRL+C."""
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.FreeConsole()
    if not kernel.AttachConsole(wintypes.DWORD(pid)):
        return 1
    try:
        peers = (wintypes.DWORD * 4)()
        count = kernel.GetConsoleProcessList(peers, 4)
        if count != 2 or set(peers[:2]) != {os.getpid(), pid}:
            return 1  # never signal a console shared with anything else
        if not kernel.SetConsoleCtrlHandler(None, True) or not kernel.GenerateConsoleCtrlEvent(0, 0):
            return 1
        return 0
    finally:
        kernel.FreeConsole()


# ---------------------------------------------------------------- copy-store

def tree_stats(root):
    files, total = 0, 0
    for folder, names, leaves in os.walk(root):
        for name in names + leaves:
            entry = os.path.join(folder, name)
            if os.path.islink(entry) or getattr(os.lstat(entry), "st_file_attributes", 0) & 0x400:
                raise SystemExit(f"Unsupported link in store: {entry}")
        for leaf in leaves:
            files += 1
            total += os.lstat(os.path.join(folder, leaf)).st_size
    return files, total


def command_copy_store(args):
    blockers = running_blockers()
    if blockers:
        print(f"STOP: running processes own or may own the store: {blockers}")
        return 2
    source = Path(args.source)
    dest = Path(args.dest)
    require_outside_profile(dest.parent if not dest.exists() else dest)
    if dest.exists():
        print(f"STOP: destination already exists: {dest}")
        return 2
    files, total = tree_stats(source)
    dest.parent.mkdir(parents=True, exist_ok=True)
    free = shutil.disk_usage(dest.parent).free
    report = {"source": str(source), "dest": str(dest), "source_files": files, "source_bytes": total,
              "dest_free_bytes": free, "required_bytes_with_20pct_margin": int(total * 1.2)}
    print(json.dumps(report, indent=1))
    if total * 1.2 > free:
        print("STOP: not enough free space for the copy with a 20% margin")
        return 2
    hashes = {}
    for folder, _, leaves in os.walk(source):
        target = dest / os.path.relpath(folder, source)
        target.mkdir(parents=True, exist_ok=True)
        for leaf in leaves:
            digest = hashlib.sha256()
            with open(os.path.join(folder, leaf), "rb") as reader, open(target / leaf, "xb") as writer:
                for block in iter(lambda: reader.read(4 << 20), b""):
                    digest.update(block)
                    writer.write(block)
            hashes[os.path.relpath(os.path.join(folder, leaf), source).replace("\\", "/")] = digest.hexdigest()
    copied_files, copied_bytes = tree_stats(dest)
    after_files, after_bytes = tree_stats(source)
    report.update(copied_files=copied_files, copied_bytes=copied_bytes, source_files_after=after_files,
                  source_bytes_after=after_bytes, source_sha256=dict(sorted(hashes.items())),
                  blockers_after=running_blockers(),
                  verified=(copied_files, copied_bytes) == (files, total) == (after_files, after_bytes))
    (dest.parent / "store_copy_receipt.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    print(f"copied files={copied_files} bytes={copied_bytes} verified={report['verified']}")
    return 0 if report["verified"] and not report["blockers_after"] else 2


# ---------------------------------------------------------------- snapshot

def bounded_stat(path, timeout):
    result = {}

    def probe():
        try:
            os.stat(path)
            result["state"] = "exists"
        except FileNotFoundError:
            result["state"] = "missing"
        except OSError as error:
            result["state"] = f"error:{getattr(error, 'winerror', None) or error.errno}"

    started = monotonic()
    worker = threading.Thread(target=probe, daemon=True)
    worker.start()
    worker.join(timeout)
    return result.get("state", "timeout"), round((monotonic() - started) * 1000)


def resolve_sample(paths, aliases, count, timeout):
    ordered = sorted(set(paths), key=lambda value: hashlib.sha256(value.encode("utf-8", "surrogatepass")).hexdigest())
    sample = ordered[:count]
    roots, results, consecutive, stopped = {}, [], 0, None
    for stored in sample:
        resolved, alias = resolve_alias(stored, aliases)
        row = {"stored": stored, "alias_id": alias, "resolved": resolved}
        for label, candidate in (("stored", stored), ("resolved", resolved)):
            if candidate is None:
                continue
            if stopped:
                row[f"{label}_state"] = "not_probed_stopped_early"
                continue
            root = path_root(candidate)
            if root not in roots:
                roots[root] = bounded_stat(root if root.endswith("\\") else root + "\\", timeout)
            if roots[root][0] != "exists":
                row[f"{label}_state"] = f"root_{roots[root][0]}"
                continue
            state, elapsed = bounded_stat(candidate, timeout)
            row[f"{label}_state"], row[f"{label}_ms"] = state, elapsed
            consecutive = consecutive + 1 if state == "timeout" else 0
            if consecutive >= 3:
                stopped = f"3 consecutive probe timeouts ({timeout} s) at {root}"
        results.append(row)
    tally = {}
    for row in results:
        key = f"stored={row.get('stored_state')} resolved={row.get('resolved_state', 'no_alias')}"
        tally[key] = tally.get(key, 0) + 1
    return {"requested": count, "sampled": len(sample), "timeout_s": timeout, "stopped_early": stopped,
            "roots": {root: {"state": state, "ms": elapsed} for root, (state, elapsed) in roots.items()},
            "tally": dict(sorted(tally.items())), "results": results}


def summarize(entries):
    per_field, shapes, roots, storage = {}, {}, {}, {}
    for entry in entries:
        field = re.sub(r"\[\d+\]", "[]", entry["f"])
        key = f"{entry['t']}.{field}"
        shape = path_shape(entry["v"])
        bucket = per_field.setdefault(key, {"values": 0, "shapes": {}})
        bucket["values"] += 1
        bucket["shapes"][shape] = bucket["shapes"].get(shape, 0) + 1
        shapes[shape] = shapes.get(shape, 0) + 1
        root = path_root(entry["v"]) if isinstance(entry["v"], str) else None
        if root:
            roots[root] = roots.get(root, 0) + 1
            storage.setdefault(plain_root_key(entry["v"]), set()).add(root)
    return {
        "per_field": dict(sorted(per_field.items())),
        "prefix_shapes": dict(sorted(shapes.items())),
        "distinct_roots": len(roots),
        "roots": dict(sorted(roots.items())),
        "storage_with_several_stored_forms": {key: sorted(forms) for key, forms in sorted(storage.items()) if len(forms) > 1},
    }


def write_snapshot(out, entries, table_counts, config, extra):
    out.mkdir(parents=True, exist_ok=True)
    entries.sort(key=lambda entry: (entry["t"], entry["id"], entry["f"]))
    digest = hashlib.sha256()
    with open(out / MANIFEST_NAME, "w", encoding="ascii", newline="\n") as handle:
        for entry in entries:
            line = entry_line(entry) + "\n"
            digest.update(line.encode("ascii"))
            handle.write(line)
    per_table = {}
    for entry in entries:
        per_table[entry["t"]] = per_table.get(entry["t"], 0) + 1
    summary = {"format_version": FORMAT_VERSION, "manifest_sha256": digest.hexdigest(), "entries": len(entries),
               "entries_per_table": dict(sorted(per_table.items())), "table_row_counts": table_counts,
               "rows_total": sum(table_counts.values()), "config": config, **summarize(entries), **extra}
    (out / SUMMARY_NAME).write_text(json.dumps(summary, indent=1, ensure_ascii=True), encoding="ascii")
    return summary


def read_config(profile):
    config = {}
    for relative in CONFIG_FILES:
        path = Path(profile) / relative
        if path.is_file():
            data = path.read_bytes()
            config[relative] = {"present": True, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                                "content": data.decode("utf-8", "replace")}
        else:
            config[relative] = {"present": False}
    return config


def scan(store, out):
    entries, counts = [], {}
    tables = store.tables()
    for index, table in enumerate(tables, start=1):
        expected = store.count(table)
        seen, before = 0, len(entries)
        for rows in store.pages(table):
            seen += len(rows)
            for row in rows:
                extract_row(table, row, entries)
        if seen != expected:
            raise RuntimeError(f"{table}: scanned {seen} rows but count() is {expected}; refusing a partial manifest")
        counts[table] = seen
        print(f"[{index}/{len(tables)}] {table}: rows={seen} path_values={len(entries) - before}", flush=True)
    return entries, counts


def command_snapshot(args):
    out = require_outside_profile(args.out)
    out.mkdir(parents=True, exist_ok=True)
    config = read_config(args.profile_dir)
    started = monotonic()

    def run(endpoint):
        store = Store(endpoint, args.credentials_file)
        return scan(store, out)

    if args.serve_copy:
        blockers = running_blockers()
        if blockers:
            print(f"STOP: {blockers} running; not starting a second SurrealDB server")
            return 2
        with OwnedServer(args.surreal_cli, args.serve_copy, out) as server:
            print(f"owned server pid {server.process.pid} at {server.endpoint} on {server.store}")
            entries, counts = run(server.endpoint)
    elif args.endpoint:
        print("NOTE: --endpoint mode cannot verify which store the server owns; point it at a copy only.")
        entries, counts = run(args.endpoint)
    else:
        raise SystemExit("snapshot needs --serve-copy or --endpoint")
    extra = {"created": strftime("%Y-%m-%dT%H:%M:%S"), "scan_seconds": round(monotonic() - started),
             "cli_sha256": sha256_file(args.surreal_cli) if args.surreal_cli else None}
    if args.resolve_sample:
        aliases = []
        alias_file = config[CONFIG_FILES[0]]
        if alias_file.get("present"):
            aliases = json.loads(alias_file["content"]).get("aliases", [])
        media = [entry["v"] for entry in entries
                 if entry["t"] == "library_item" and entry["f"] == "media_path" and isinstance(entry["v"], str)]
        extra["resolve_sample"] = resolve_sample(media, aliases, args.resolve_sample, args.probe_timeout)
    summary = write_snapshot(out, entries, counts, config, extra)
    print(json.dumps({key: summary[key] for key in ("manifest_sha256", "entries", "rows_total", "distinct_roots",
                                                    "prefix_shapes")}, indent=1))
    for relative, item in config.items():
        print(f"{relative}: sha256={item.get('sha256')} present={item['present']}")
    if args.resolve_sample:
        sample = extra["resolve_sample"]
        print(f"resolve sample: {json.dumps(sample['tally'])} stopped_early={sample['stopped_early']}")
    return 0


# ---------------------------------------------------------------- compare

def load_manifest(folder):
    entries = {}
    with open(Path(folder) / MANIFEST_NAME, encoding="ascii") as handle:
        for line in handle:
            entry = json.loads(line)
            key = (entry["t"], entry["id"], entry["f"])
            if key in entries:
                raise SystemExit(f"Duplicate manifest key {key} in {folder}")
            entries[key] = entry["v"]
    return entries, json.loads((Path(folder) / SUMMARY_NAME).read_text(encoding="ascii"))


def command_compare(args):
    before, before_summary = load_manifest(args.before)
    after, after_summary = load_manifest(args.after)
    removed = sorted(key for key in before if key not in after)
    added = sorted(key for key in after if key not in before)
    changed = sorted(key for key in before if key in after and before[key] != after[key])
    config_changed = [name for name in CONFIG_FILES
                      if {k: v for k, v in before_summary["config"].get(name, {}).items() if k != "content"}
                      != {k: v for k, v in after_summary["config"].get(name, {}).items() if k != "content"}]
    count_changed = {}
    if not args.ignore_table_counts:
        tables = set(before_summary["table_row_counts"]) | set(after_summary["table_row_counts"])
        count_changed = {table: [before_summary["table_row_counts"].get(table), after_summary["table_row_counts"].get(table)]
                         for table in sorted(tables)
                         if before_summary["table_row_counts"].get(table) != after_summary["table_row_counts"].get(table)}
    print(f"before: entries={len(before)} manifest_sha256={before_summary['manifest_sha256']}")
    print(f"after:  entries={len(after)} manifest_sha256={after_summary['manifest_sha256']}")
    print(f"removed={len(removed)} added={len(added)} changed={len(changed)} "
          f"config_changed={len(config_changed)} table_count_changed={len(count_changed)}")
    for label, keys in (("REMOVED", removed), ("ADDED", added), ("CHANGED", changed)):
        for key in keys[:args.limit]:
            detail = {"table": key[0], "id": key[1], "field": key[2]}
            if key in before:
                detail["before"] = before[key]
            if key in after:
                detail["after"] = after[key]
            print(f"{label} {json.dumps(detail, ensure_ascii=True)}")
    for name in config_changed:
        print(f"CONFIG {name}: before={before_summary['config'].get(name, {}).get('sha256')} "
              f"after={after_summary['config'].get(name, {}).get('sha256')}")
    for table, pair in list(count_changed.items())[:args.limit]:
        print(f"TABLE_COUNT {table}: before={pair[0]} after={pair[1]}")
    identical = not (removed or added or changed or config_changed or count_changed)
    if identical and before_summary["manifest_sha256"] != after_summary["manifest_sha256"]:
        print("MANIFEST_HASH differs although entries are equal")
        identical = False
    print("RESULT: IDENTICAL" if identical else "RESULT: DIFFERENT")
    return 0 if identical else 1


# ---------------------------------------------------------------- self-test

def command_self_test(_args):
    rows = {
        "library_item": [
            {"id": "library_item:a", "media_path": "\\\\?\\UNC\\MIR\\home\\Video\\a.mkv", "thumbnail_path": None,
             "source_uri": "https://example.invalid/a", "title": "C: not a path"},
            {"id": "library_item:b", "media_path": "Z:\\Video\\b.mkv", "thumbnail_path": "C:\\p\\t.jpg",
             "source_uri": "\\\\mir\\home\\Video\\b.mkv"},
        ],
        "job": [{"id": "job:1", "logs_path": "logs/jobs/1.jsonl",
                 "params_json": json.dumps({"output_dir": "subs", "url": "https://x.invalid/",
                                            "destination_resolution": {"actual_dir": "Z:/Video/subs"},
                                            "inputs": [{"file": {"path": "D:\\work\\in.wav"}}]})}],
        "video_library": [{"id": "video_library:v", "root_path": "Z:\\Video"}],
    }

    def build(data, folder, aliases="{}"):
        entries = []
        for table, table_rows in data.items():
            for row in table_rows:
                extract_row(table, row, entries)
        config = {name: {"present": True, "bytes": len(aliases), "content": aliases,
                         "sha256": hashlib.sha256(aliases.encode()).hexdigest()} for name in CONFIG_FILES}
        return write_snapshot(Path(folder), entries, {table: len(table_rows) for table, table_rows in data.items()}, config, {})

    def compare(left, right):
        return command_compare(argparse.Namespace(before=left, after=right, limit=5, ignore_table_counts=False))

    checks = []
    with tempfile.TemporaryDirectory() as work:
        first = build(rows, f"{work}/a")
        build(rows, f"{work}/b")
        found = {(e["t"], e["id"], e["f"]): e["v"] for e in map(json.loads, open(f"{work}/a/{MANIFEST_NAME}", encoding="ascii"))}
        checks.append(("declared null kept", found[("library_item", "library_item:a", "thumbnail_path")] is None))
        checks.append(("url in declared field kept", ("library_item", "library_item:a", "source_uri") in found))
        checks.append(("non-path text ignored", ("library_item", "library_item:a", "title") not in found))
        checks.append(("relative declared kept", found[("job", "job:1", "logs_path")] == "logs/jobs/1.jsonl"))
        checks.append(("json key relative kept", found[("job", "job:1", "params_json#.output_dir")] == "subs"))
        checks.append(("json nested absolute", found[("job", "job:1", "params_json#.inputs[0].file.path")] == "D:\\work\\in.wav"))
        checks.append(("json url ignored", ("job", "job:1", "params_json#.url") not in found))
        checks.append(("shapes", first["prefix_shapes"].get("verbatim_unc") == 1 and first["prefix_shapes"].get("unc") == 1
                       and first["prefix_shapes"].get("drive_forward_slash") == 1))
        checks.append(("same storage, several forms", first["storage_with_several_stored_forms"]
                       == {"\\\\mir\\home": ["\\\\?\\UNC\\MIR\\home", "\\\\mir\\home"], "z:": ["Z:/", "Z:\\"]}))
        checks.append(("identical compares equal", compare(f"{work}/a", f"{work}/b") == 0))
        changed = json.loads(json.dumps(rows))
        changed["library_item"][1]["media_path"] = "z:\\Video\\b.mkv"  # case-only change must be detected
        build(changed, f"{work}/c")
        checks.append(("case-only change detected", compare(f"{work}/a", f"{work}/c") == 1))
        dropped = json.loads(json.dumps(rows))
        dropped["library_item"].pop()
        build(dropped, f"{work}/d")
        checks.append(("removed row detected", compare(f"{work}/a", f"{work}/d") == 1))
        build(rows, f"{work}/e", aliases='{"aliases":[]}')
        checks.append(("config change detected", compare(f"{work}/a", f"{work}/e") == 1))
        alias = [{"status": "active", "id": "x", "from_root": "\\\\?\\UNC\\MIR\\home\\Video", "to_root": "Z:\\Video"}]
        checks.append(("alias resolution", resolve_alias("\\\\mir\\HOME\\video\\Sub\\a.mkv", alias) == ("Z:\\Video\\Sub\\a.mkv", "x")))
        checks.append(("alias no partial component", resolve_alias("\\\\mir\\home\\Video2\\a.mkv", alias) == (None, None)))
        missing = os.path.join(work, "absent.bin")
        checks.append(("bounded stat missing", bounded_stat(missing, 1.0)[0] == "missing"))
        checks.append(("bounded stat exists", bounded_stat(work, 1.0)[0] == "exists"))
        sample = resolve_sample([missing, work], [], 2, 1.0)
        states = lambda result: [(row["stored"], row["stored_state"]) for row in result["results"]]
        checks.append(("sample deterministic", sample["sampled"] == 2
                       and states(resolve_sample([work, missing], [], 2, 1.0)) == states(sample)))
        try:
            Store("http://127.0.0.1:9").query("DELETE job")
            checks.append(("write statement refused", False))
        except RuntimeError as error:
            checks.append(("write statement refused", "Only read" in str(error)))
    failed = [name for name, ok in checks if not ok]
    for name, ok in checks:
        print(f"{'PASS' if ok else 'FAIL'} {name}")
    print(f"self-test: {len(checks) - len(failed)}/{len(checks)} passed")
    return 1 if failed else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    modes = parser.add_subparsers(dest="mode", required=True)
    copy = modes.add_parser("copy-store")
    copy.add_argument("--source", required=True, help="stopped profile's surrealkv directory (read-only)")
    copy.add_argument("--dest", required=True, help="new store_copy directory outside the profile")
    snapshot = modes.add_parser("snapshot")
    snapshot.add_argument("--profile-dir", required=True, help="profile directory holding config/ (read-only)")
    snapshot.add_argument("--out", required=True)
    snapshot.add_argument("--serve-copy", help="store COPY directory; the script starts and stops its own server")
    snapshot.add_argument("--surreal-cli", help="pinned surreal.exe, required with --serve-copy")
    snapshot.add_argument("--endpoint", help="http://127.0.0.1:<port> of a server already running on a copy")
    snapshot.add_argument("--credentials-file", help="JSON with user/password; values are never printed")
    snapshot.add_argument("--resolve-sample", type=int, default=0)
    snapshot.add_argument("--probe-timeout", type=float, default=1.5)
    compare = modes.add_parser("compare")
    compare.add_argument("before")
    compare.add_argument("after")
    compare.add_argument("--limit", type=int, default=20)
    compare.add_argument("--ignore-table-counts", action="store_true")
    modes.add_parser("self-test")
    helper = modes.add_parser("signal-owned")  # internal: graceful stop of the server this script started
    helper.add_argument("pid", type=int)
    args = parser.parse_args()
    if args.mode == "signal-owned":
        return signal_owned_console(args.pid)
    if args.mode == "snapshot" and args.serve_copy and not args.surreal_cli:
        parser.error("--serve-copy needs --surreal-cli")
    return {"copy-store": command_copy_store, "snapshot": command_snapshot,
            "compare": command_compare, "self-test": command_self_test}[args.mode](args)


if __name__ == "__main__":
    sys.exit(main())
