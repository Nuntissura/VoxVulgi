from contextlib import closing
import ctypes
from pathlib import Path
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "product/engine/resources/tooling"))
import surreal_first_launch as migration


class InstalledMigrationBackup(unittest.TestCase):
    @unittest.skipUnless(os.name == "nt", "installed profile migration uses Windows filesystem semantics")
    def test_stopped_wal_is_recovered_only_in_scratch(self):
        with tempfile.TemporaryDirectory() as name:
            profile = Path(name)
            source = profile / "db/app.sqlite"
            archive = profile / "sqlite_backup/legacy_app.sqlite"
            source.parent.mkdir()
            archive.parent.mkdir()
            subprocess.run([sys.executable, "-c", """
import os, sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("CREATE TABLE retained_job (id TEXT PRIMARY KEY, priority INTEGER)")
c.commit()
c.execute("PRAGMA journal_mode=WAL")
c.execute("PRAGMA wal_autocheckpoint=0")
c.execute("INSERT INTO retained_job VALUES ('from_wal', 19)")
c.commit()
os._exit(0)
""", str(source)], check=True)
            files = migration._source_files(source, archive, allow_sidecars=True)
            self.assertIn("-wal", files)
            hashes = migration._source_hashes(files)
            with closing(sqlite3.connect(source.as_uri() + "?mode=ro&immutable=1", uri=True)) as conn:
                self.assertEqual(conn.execute("SELECT * FROM retained_job").fetchall(), [])
            stage = profile / "stage"
            stage.mkdir()
            standalone = archive.with_name("app.sqlite")
            migration._recover_detached_backup(files, standalone, stage)
            self.assertEqual(migration._source_hashes(files), hashes)
            with closing(sqlite3.connect(standalone.as_uri() + "?mode=ro&immutable=1", uri=True)) as conn:
                self.assertEqual(conn.execute("PRAGMA integrity_check").fetchall(), [("ok",)])
                self.assertEqual(conn.execute("SELECT * FROM retained_job").fetchall(), [("from_wal", 19)])
            migration._ensure_no_sidecars(standalone)
            files["-wal"].rename(archive.with_name(archive.name + "-wal"))
            resumed = migration._source_files(source, archive, allow_sidecars=True)
            self.assertEqual(migration._source_hashes(resumed), hashes)
            self.assertFalse(list(stage.iterdir()))

    @unittest.skipUnless(os.name == "nt", "requires Windows SQLite file share modes")
    def test_windows_lease_allows_python_read_and_rename_but_denies_writes(self):
        from ctypes import wintypes

        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        create_file = kernel.CreateFileW
        create_file.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
                               wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
        create_file.restype = wintypes.HANDLE
        kernel.CloseHandle.argtypes = [wintypes.HANDLE]
        kernel.CloseHandle.restype = wintypes.BOOL
        invalid_handle = wintypes.HANDLE(-1).value
        generic_read, share_read, share_delete, open_existing = 0x80000000, 1, 4, 3

        with tempfile.TemporaryDirectory() as name:
            directory = Path(name).resolve()
            source = directory / "app.sqlite"
            archived = directory / "legacy_app.sqlite"
            with closing(sqlite3.connect(source)) as connection:
                connection.execute("CREATE TABLE retained_setting (value TEXT)")
                connection.execute("INSERT INTO retained_setting VALUES ('saved')")
                connection.commit()
            original = source.read_bytes()
            with source.open("rb+") as writer:
                self.assertEqual(create_file(str(source), generic_read, share_read | share_delete, None,
                                             open_existing, 0, None), invalid_handle)
                self.assertEqual(ctypes.get_last_error(), 32)
                self.assertFalse(writer.closed)
            lease = create_file(str(source), generic_read, share_read | share_delete, None, open_existing, 0, None)
            self.assertNotEqual(lease, invalid_handle)
            try:
                with self.assertRaises(PermissionError):
                    source.open("rb+")
                self.assertEqual(source.read_bytes(), original)
                with closing(sqlite3.connect(source.as_uri() + "?mode=ro&immutable=1", uri=True)) as connection:
                    self.assertEqual(connection.execute("SELECT value FROM retained_setting").fetchone(), ("saved",))
                source.rename(archived)
                self.assertEqual(archived.read_bytes(), original)
                with self.assertRaises(PermissionError):
                    archived.open("rb+")
            finally:
                kernel.CloseHandle(lease)


if __name__ == "__main__":
    unittest.main()
