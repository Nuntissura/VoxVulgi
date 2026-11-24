"""Exercise the removal-history migration against disposable SQLite records."""

from pathlib import Path
import sqlite3
import unittest


MIGRATION = Path(__file__).parents[1] / "src" / "library_removal_history.sql"


class LibraryRemovalHistoryTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript("""
            PRAGMA foreign_keys = ON;
            CREATE TABLE library_item(
                id TEXT PRIMARY KEY, title TEXT NOT NULL, media_path TEXT NOT NULL,
                file_status TEXT NOT NULL, file_status_changed_at_ms INTEGER,
                file_status_change_source TEXT, file_delete_method TEXT
            );
            CREATE TABLE media_source_identity(
                service TEXT NOT NULL, media_id TEXT NOT NULL, library_item_id TEXT,
                PRIMARY KEY(service, media_id)
            );
            CREATE TABLE media_source_membership(
                service TEXT NOT NULL, media_id TEXT NOT NULL, source_subscription_id TEXT NOT NULL,
                PRIMARY KEY(service, media_id, source_subscription_id)
            );
            INSERT INTO library_item VALUES
                ('selected', 'First title', 'first.mkv', 'available', NULL, NULL, NULL),
                ('other', 'Other title', 'other.mkv', 'available', NULL, NULL, NULL),
                ('legacy', 'Legacy title', 'legacy.mkv', 'operator_deleted', 10, 'operator', 'trash'),
                ('legacy-queued', 'Queued restore', 'queued.mkv',
                    'operator_deleted', 20, 'operator_manual_redownload', 'permanent');
            INSERT INTO media_source_identity VALUES
                ('youtube', 'same-key', 'selected'),
                ('youtube', 'alias-key', 'selected'),
                ('instagram', 'same-key', 'other'),
                ('youtube', 'legacy-key', 'legacy'),
                ('youtube', 'legacy-queued-key', 'legacy-queued');
            INSERT INTO media_source_membership VALUES
                ('youtube', 'same-key', 'playlist-a'),
                ('youtube', 'same-key', 'playlist-b'),
                ('youtube', 'alias-key', 'playlist-a'),
                ('instagram', 'same-key', 'other-provider'),
                ('youtube', 'legacy-key', 'playlist-a'),
                ('youtube', 'legacy-queued-key', 'playlist-b');
        """)
        self.db.executescript(MIGRATION.read_text(encoding="utf-8"))

    def history(self, item):
        return self.db.execute("""
            SELECT title, media_path, removed_at_ms, delete_method, restored_at_ms
            FROM library_removal_history WHERE item_id = ? ORDER BY id
        """, (item,)).fetchall()

    def source_history(self, source):
        return self.db.execute("""
            SELECT h.item_id, h.title FROM library_removal_history h
            JOIN library_removal_history_source s ON s.removal_id = h.id
            WHERE s.subscription_id = ? ORDER BY h.id DESC
        """, (source,)).fetchall()

    def test_backfill_preserves_known_dates_and_uses_unknown_after_legacy_restore_request(self):
        self.assertEqual(self.history("legacy"), [
            ("Legacy title", "legacy.mkv", 10, "trash", None),
        ])
        self.assertEqual(self.history("legacy-queued"), [
            ("Queued restore", "queued.mkv", None, "permanent", None),
        ])
        self.assertEqual(self.history("selected"), [])
        self.assertEqual(self.source_history("playlist-a"), [("legacy", "Legacy title")])
        self.assertEqual(self.source_history("playlist-b"), [("legacy-queued", "Queued restore")])

    def test_removal_history_survives_rename_restore_and_membership_change(self):
        self.db.execute("UPDATE library_item SET file_status = 'delete_pending' WHERE id = 'selected'")
        self.assertEqual(self.history("selected"), [])
        self.db.execute("""
            UPDATE library_item SET file_status = 'operator_deleted',
                file_status_changed_at_ms = 100, file_delete_method = 'trash'
            WHERE id = 'selected'
        """)
        self.assertEqual(self.source_history("playlist-a"), [
            ("selected", "First title"), ("legacy", "Legacy title"),
        ])
        self.assertEqual(self.source_history("playlist-b"), [
            ("selected", "First title"), ("legacy-queued", "Queued restore"),
        ])
        self.assertEqual(self.source_history("other-provider"), [])

        self.db.execute("""
            UPDATE library_item SET file_status_changed_at_ms = 200,
                file_status_change_source = 'operator_manual_redownload'
            WHERE id = 'selected'
        """)
        self.assertEqual(self.history("selected"), [
            ("First title", "first.mkv", 100, "trash", None),
        ])

        self.db.execute("""
            UPDATE library_item SET file_status = 'available', file_status_changed_at_ms = 300,
                title = 'Second title', media_path = 'second.mkv'
            WHERE id = 'selected'
        """)
        self.db.execute("DELETE FROM media_source_membership WHERE source_subscription_id = 'playlist-b'")
        self.db.execute("""
            UPDATE library_item SET file_status = 'operator_deleted',
                file_status_changed_at_ms = 400, file_delete_method = 'permanent'
            WHERE id = 'selected'
        """)
        self.assertEqual(self.history("selected"), [
            ("First title", "first.mkv", 100, "trash", 300),
            ("Second title", "second.mkv", 400, "permanent", None),
        ])
        self.assertEqual(self.source_history("playlist-a"), [
            ("selected", "Second title"), ("selected", "First title"), ("legacy", "Legacy title"),
        ])
        self.assertEqual(self.source_history("playlist-b"), [
            ("selected", "First title"), ("legacy-queued", "Queued restore"),
        ])
        self.assertEqual(self.history("other"), [])

    def test_rolled_back_removal_leaves_no_history_or_membership(self):
        with self.assertRaisesRegex(RuntimeError, "abort removal"):
            with self.db:
                self.db.execute("""
                    UPDATE library_item SET file_status = 'operator_deleted'
                    WHERE id = 'selected'
                """)
                raise RuntimeError("abort removal")
        self.assertEqual(self.history("selected"), [])
        self.assertEqual(self.source_history("playlist-a"), [("legacy", "Legacy title")])
        self.assertEqual(self.db.execute(
            "SELECT file_status FROM library_item WHERE id = 'selected'",
        ).fetchone(), ("available",))


if __name__ == "__main__":
    unittest.main()
