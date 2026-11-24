import sqlite3
import unittest
from unittest.mock import patch

import surreal_full_transfer as transfer


class FullTransferTests(unittest.TestCase):
    def setUp(self):
        self.source = sqlite3.connect(":memory:")
        self.addCleanup(self.source.close)

    def test_native_job_keeps_worker_lookup_id(self):
        self.source.execute("CREATE TABLE job(id TEXT PRIMARY KEY, status TEXT)")
        self.source.execute("INSERT INTO job(rowid,id,status) VALUES(31,'job-1','queued')")
        table, = transfer.read_layout(self.source).tables
        row = self.source.execute("SELECT rowid,* FROM job").fetchone()
        self.assertEqual(transfer._surreal_record(table, row), {
            "id": "job-1", "vv_id": "job-1", "vv_sqlite_rowid": 31, "status": "queued",
        })

    def test_generic_composite_identity_and_storage_type_are_preserved(self):
        self.source.execute("CREATE TABLE sample(a TEXT, b TEXT, payload, PRIMARY KEY(a,b))")
        self.source.executemany("INSERT INTO sample VALUES(?,?,?)", [
            ("ab__c", "d", b"\x00\xff"), ("ab", "c__d", "payload"),
            (None, "d", 1), (None, "d", 1.0),
        ])
        table, = transfer.read_layout(self.source).tables
        rows = self.source.execute("SELECT rowid,* FROM sample ORDER BY rowid").fetchall()
        native = [transfer._surreal_record(table, row) for row in rows]
        self.assertEqual(len({record["id"] for record in native}), len(rows))
        for row, record in zip(rows, native, strict=True):
            self.assertEqual(transfer._decoded_values(table, record, False), (row[0], row[1:]))
        self.assertFalse(transfer._same_value(1, 1.0))

    def test_rejects_same_count_value_corruption(self):
        self.source.execute("CREATE TABLE sample(id INTEGER PRIMARY KEY, value TEXT)")
        self.source.execute("INSERT INTO sample VALUES(3,'original')")
        table, = transfer.read_layout(self.source).tables
        self.assertEqual(table.rowid_alias, "id")
        row = self.source.execute("SELECT rowid,* FROM sample").fetchone()
        record = transfer._surreal_record(table, row)
        record.update(vv_transfer_key=record["id"], vv_transfer_uuid=False, value="different")
        with patch.object(transfer, "_native_pages", return_value=iter([[record]])):
            with self.assertRaisesRegex(ValueError, r"sample\.value, rowid 3"):
                transfer._verify_table(None, self.source, table, 1)

    def test_accepts_native_uuid_only_when_id_matches_its_canonical_text(self):
        self.source.execute("CREATE TABLE ingest_provenance(item_id TEXT PRIMARY KEY)")
        key = "0000cd45-cb41-4550-b422-632eca2336f8"
        self.source.execute("INSERT INTO ingest_provenance VALUES(?)", (key,))
        table, = transfer.read_layout(self.source).tables
        row = self.source.execute("SELECT rowid,* FROM ingest_provenance").fetchone()
        record = transfer._surreal_record(table, row)
        record.update(vv_transfer_key=key, vv_transfer_uuid=True)
        with patch.object(transfer, "_native_pages", return_value=iter([[record]])), patch.object(
            transfer, "_count", return_value=1
        ):
            transfer._verify_table(None, self.source, table, 1)
        record["vv_transfer_uuid"] = False
        with patch.object(transfer, "_native_pages", return_value=iter([[record]])):
            with self.assertRaisesRegex(ValueError, "Native record identity differs"):
                transfer._verify_table(None, self.source, table, 1)

    def test_native_rollback_can_distinguish_missing_values_from_null(self):
        self.source.execute("CREATE TABLE sample(id TEXT PRIMARY KEY, a TEXT, b TEXT)")
        table, = transfer.read_layout(self.source).tables
        record = {"vv_id": "new", "a": None}
        rowid, values = transfer._decoded_values(table, record, True)
        self.assertIsNone(rowid)
        self.assertEqual(values[:2], ("new", None))
        self.assertIs(values[2], transfer.MISSING)

    def test_transport_escapes_arbitrary_text_without_changing_native_identifier_types(self):
        canonical_id = "0000cd45-cb41-4550-b422-632eca2336f8"
        self.assertEqual(transfer._transport_record({
            "id": canonical_id, "vv_id": canonical_id, "job_id": canonical_id,
            "raw_title": "tripleS : dijkstra", "raw_title_date": "2025-01-02",
            "raw_title_uuid": canonical_id, "legacy_job_id": canonical_id.upper(),
            "empty": "", "literal_prefix": "~keep", "blob": "AP8=",
        }), {
            "id": canonical_id, "vv_id": canonical_id, "job_id": canonical_id,
            "raw_title": "~tripleS : dijkstra", "raw_title_date": "~2025-01-02",
            "raw_title_uuid": "~" + canonical_id, "legacy_job_id": "~" + canonical_id.upper(),
            "empty": "~", "literal_prefix": "~~keep", "blob": "~AP8=",
        })


if __name__ == "__main__":
    unittest.main()
