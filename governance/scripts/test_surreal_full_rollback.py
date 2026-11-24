"""Exercise rollback SQL against original schema using a native RPC response fixture."""

from contextlib import closing
from pathlib import Path
import re
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

import surreal_full_transfer as transfer
from surreal_full_rollback import rollback


class NativeFixture:
    def __init__(self, run_dir, source):
        self.run_dir = run_dir
        self.run_dir.mkdir()
        self.pid = 1
        self.rows = {}
        with closing(sqlite3.connect(source)) as conn:
            layout = transfer.read_layout(conn)
            self.specs = {spec.name: spec for spec in layout.tables}
            for name, spec in self.specs.items():
                self.rows[name] = {}
                for row in conn.execute(f'SELECT rowid,* FROM "{name}"'):
                    self.put(name, row[0], *row[1:])
        counts = {name: len(rows) for name, rows in self.rows.items()}
        self.manifest = dict(
            status="complete", format_version=transfer.FORMAT_VERSION, exact_verified=True,
            source_sha256=transfer.sha256_file(source), schema=layout.schema,
            user_version=layout.user_version, application_id=layout.application_id,
            encoding=layout.encoding, sqlite_sequence=dict(layout.sequence), counts=counts,
            table_count=len(counts), row_count=sum(counts.values()),
        )

    def put(self, name, rowid, *values, omit=()):
        raw = transfer._surreal_record(self.specs[name], (rowid, *values))
        key = raw.pop("id")
        raw.update(vv_transfer_key=key, vv_transfer_uuid=False)
        for field in omit:
            del raw[field]
        self.rows[name][key] = raw

    def query(self, sql, params=None):
        if sql == f"SELECT * FROM ONLY {transfer.MANIFEST}":
            return [self.manifest]
        if match := re.fullmatch(r"SELECT count\(\) AS total FROM (\w+) GROUP ALL", sql):
            return [[{"total": len(self.rows[match[1]])}]]
        if match := re.search(r" FROM (\w+)(?::`(.*?)`>\.\.)? LIMIT \$limit$", sql):
            table, after = match.groups()
            rows = self.rows[table]
            return [[rows[key] for key in sorted(rows) if after is None or key > after][:params["limit"]]]
        raise AssertionError(sql)


class FullRollbackTests(unittest.TestCase):
    def setUp(self):
        local = Path(__file__).resolve().parents[2] / ".local"
        self.temp = self.enterContext(tempfile.TemporaryDirectory(prefix="wp0353_rollback_test_", dir=local))
        self.root = Path(self.temp)
        self.source = self.root / "baseline.sqlite"
        self.destination = self.root / "restored.sqlite"
        with closing(sqlite3.connect(self.source)) as conn:
            conn.executescript("""
                PRAGMA user_version=68;
                PRAGMA application_id=91;
                CREATE TABLE tiktok_subscription(id TEXT PRIMARY KEY, title TEXT NOT NULL);
                CREATE TABLE library_item(id TEXT PRIMARY KEY, source_path TEXT NOT NULL,
                    subscription_id TEXT REFERENCES tiktok_subscription(id), content BLOB);
                CREATE TABLE job(id TEXT PRIMARY KEY, item_id TEXT REFERENCES library_item(id),
                    status TEXT NOT NULL, attempt_no INTEGER NOT NULL, note TEXT DEFAULT 'queued');
                CREATE TABLE job_attempt(job_id TEXT REFERENCES job(id), attempt_no INTEGER, reason TEXT,
                    PRIMARY KEY(job_id,attempt_no));
                CREATE TABLE job_selected_download(job_id TEXT PRIMARY KEY REFERENCES job(id), ordinal INTEGER);
                CREATE TABLE archive_event(id INTEGER PRIMARY KEY AUTOINCREMENT, reason TEXT);
                CREATE TABLE derived_projection_state(id TEXT PRIMARY KEY, revision INTEGER);
                CREATE TABLE storage_types(category TEXT, part INTEGER, payload, PRIMARY KEY(category,part));
                CREATE INDEX library_subscription ON library_item(subscription_id);
                CREATE TRIGGER job_bump AFTER INSERT ON job BEGIN
                    UPDATE derived_projection_state SET revision=revision+1 WHERE id='queue';
                END;
                INSERT INTO derived_projection_state VALUES ('queue', 0);
                INSERT INTO tiktok_subscription(rowid,id,title) VALUES (7,'origin','Older');
                INSERT INTO library_item(rowid,id,source_path,subscription_id,content)
                    VALUES (10,'keep','old.mkv','origin',x'0102'), (99,'remove','remove.mkv','origin',NULL);
                INSERT INTO job(rowid,id,item_id,status,attempt_no) VALUES
                    (9,'retry','keep','queued',1), (12,'gone','remove','failed',1);
                INSERT INTO job_selected_download VALUES ('retry',0);
                INSERT INTO archive_event VALUES (50,'removed');
                DELETE FROM archive_event;
                INSERT INTO storage_types VALUES ('number',1,1), ('nullable',NULL, x'ff00'), ('nullable',NULL,'ë');
            """)
        self.native = NativeFixture(self.root / "native", self.source)
        self.enterContext(patch.object(transfer, "SQLITE_TABLE_COUNT", len(self.native.rows)))

    def test_replays_changes_links_attempts_order_types_and_preserves_ddl(self):
        db = self.native
        db.put("tiktok_subscription", 7, "origin", "Renamed")
        db.put("tiktok_subscription", None, "new-sub", "New subscription")
        db.put("library_item", None, "new-media", "NAS/test/new.mkv", "new-sub", b"\x00\xff")
        del db.rows["library_item"]["remove"]
        db.put("job", 9, "retry", "keep", "queued", 2, "backoff")
        db.put("job", None, "new-job", "new-media", "succeeded", 1, "ignored", omit=("note",))
        del db.rows["job"]["gone"]
        db.put("job_attempt", None, "retry", 1, "interrupted")
        db.put("job_selected_download", 1, "retry", 1)
        db.put("job_selected_download", None, "new-job", 0)
        db.put("archive_event", None, 60, "native media saved")
        db.manifest["sqlite_sequence"]["archive_event"] = 75
        db.put("derived_projection_state", 1, "queue", 200)
        db.put("storage_types", 1, "number", 1, 1.0)

        proof = rollback(db, self.source, self.destination, self.root)
        self.assertEqual(proof["quick_check"], "ok")
        self.assertEqual(proof["foreign_key_check"], "ok")
        self.assertEqual(proof["tables"]["library_item"]["count"], 2)
        self.assertEqual(proof["sqlite_sequence"], {"archive_event": 75})
        self.assertEqual(transfer.sha256_file(self.source), db.manifest["source_sha256"])

        with closing(sqlite3.connect(self.destination)) as conn:
            self.assertEqual(transfer.read_layout(conn).schema, db.manifest["schema"])
            self.assertEqual(conn.execute("SELECT rowid,id FROM library_item ORDER BY rowid").fetchall(),
                             [(10, "keep"), (100, "new-media")])
            self.assertEqual(conn.execute("""
                SELECT j.id,j.status,j.note,l.source_path,l.content,s.title
                FROM job j JOIN library_item l ON l.id=j.item_id
                JOIN tiktok_subscription s ON s.id=l.subscription_id ORDER BY j.id
            """).fetchall(), [
                ("new-job", "succeeded", "queued", "NAS/test/new.mkv", b"\x00\xff", "New subscription"),
                ("retry", "queued", "backoff", "old.mkv", b"\x01\x02", "Renamed"),
            ])
            self.assertEqual(conn.execute("SELECT job_id FROM job_selected_download ORDER BY ordinal").fetchall(),
                             [("new-job",), ("retry",)])
            self.assertEqual(conn.execute("SELECT * FROM job_attempt").fetchall(), [("retry", 1, "interrupted")])
            self.assertEqual(conn.execute("SELECT revision FROM derived_projection_state").fetchone(), (200,))
            self.assertEqual(conn.execute("SELECT typeof(payload) FROM storage_types ORDER BY rowid").fetchall(),
                             [("real",), ("blob",), ("text",)])
            conn.execute("INSERT INTO job(id,status,attempt_no) VALUES ('reopen','queued',1)")
            self.assertEqual(conn.execute("SELECT revision FROM derived_projection_state").fetchone(), (201,))
            self.assertEqual(conn.execute("INSERT INTO archive_event(reason) VALUES ('next')").lastrowid, 76)

    def test_broken_native_link_does_not_publish_partial_restore(self):
        self.native.put("job", None, "broken", "missing", "succeeded", 1, "queued")
        with self.assertRaisesRegex(ValueError, "foreign-key verification"):
            rollback(self.native, self.source, self.destination, self.root)
        self.assertFalse(self.destination.exists())
        self.assertEqual(list(self.root.glob("rollback_*.partial")), [])


if __name__ == "__main__":
    unittest.main()
