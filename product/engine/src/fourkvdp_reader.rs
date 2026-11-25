//! Read-only reader for the third-party 4K Video Downloader+ (4KVDP) app-state database.
//!
//! This is the only place the engine opens that database. It is opened read-only
//! (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`) and never written. SurrealDB code uses
//! [`Legacy4kvdpStateDb`], whose signatures name no SQLite type; the connection-level functions
//! below it are the unchanged originals that the SQLite `subscriptions` code still calls.

use crate::subscriptions::{youtube_video_id_from_url, FourkvdDownloadEvidence, Legacy4kvdpStateRow};
use crate::Result;
use rusqlite::OpenFlags;

/// The only conversion from a SQLite error: the error text, as `EngineError::Database` showed it
/// when it carried the SQLite error itself.
impl From<rusqlite::Error> for crate::EngineError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}
use std::path::Path;

/// An open, read-only 4KVDP app-state database.
pub(crate) struct Legacy4kvdpStateDb {
    conn: rusqlite::Connection,
}

impl Legacy4kvdpStateDb {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        Ok(Self { conn: open_legacy_4kvdp_state_db(path)? })
    }

    pub(crate) fn state_rows(&self) -> Result<Vec<Legacy4kvdpStateRow>> {
        read_legacy_4kvdp_state_rows(&self.conn)
    }

    pub(crate) fn has_download_evidence_schema(&self) -> Result<bool> {
        has_4kvdp_download_evidence_schema(&self.conn)
    }

    pub(crate) fn download_evidence(&self) -> Result<Vec<FourkvdDownloadEvidence>> {
        read_4kvdp_download_evidence(&self.conn)
    }

    /// Streams `subscription_entries` as `(downloader_subscription_info_id, reference, status)`
    /// in `downloader_subscription_info_id, id` order, one row at a time.
    pub(crate) fn for_each_subscription_entry(
        &self, mut entry: impl FnMut(i64, String, i64),
    ) -> Result<()> {
        let mut statement = self.conn.prepare(
                "SELECT downloader_subscription_info_id, reference, status FROM subscription_entries
                 ORDER BY downloader_subscription_info_id ASC, id ASC",
        )?;
        let mut entries = statement.query([])?;
        while let Some(row) = entries.next()? {
            let subscription: i64 = row.get(0)?;
            let reference: String = row.get(1)?;
            let status: i64 = row.get(2)?;
            entry(subscription, reference, status);
        }
        Ok(())
    }
}

pub(crate) fn open_legacy_4kvdp_state_db(path: &Path) -> Result<rusqlite::Connection> {
    rusqlite::Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(Into::into)
}

pub(crate) fn read_4kvdp_download_evidence(
    legacy_conn: &rusqlite::Connection,
) -> Result<Vec<FourkvdDownloadEvidence>> {
    if !has_4kvdp_download_evidence_schema(legacy_conn)? {
        return Ok(Vec::new());
    }
    let mut stmt = legacy_conn.prepare(
        r#"
SELECT d.id, m.id, u.id, COALESCE(d.filename, ''), COALESCE(u.url, '')
FROM download_item d
JOIN media_item_description m ON m.download_item_id=d.id
JOIN url_description u ON u.media_item_description_id=m.id
WHERE lower(COALESCE(u.service_name, ''))='youtube'
ORDER BY d.id ASC, m.id ASC, u.id ASC
"#,
    )?;
    let rows = stmt
        .query_map([], |row| {
            let download_id: i64 = row.get(0)?;
            let description_id: i64 = row.get(1)?;
            let url_id: i64 = row.get(2)?;
            let filename: String = row.get(3)?;
            let source_url: String = row.get(4)?;
            Ok((
                format!("{download_id}:{description_id}:{url_id}"),
                filename,
                source_url,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(rows
        .into_iter()
        .filter_map(|(record_key, filename, source_url)| {
            if filename.trim().is_empty() {
                return None;
            }
            let media_id = youtube_video_id_from_url(&source_url)?;
            Some(FourkvdDownloadEvidence {
                record_key,
                filename,
                source_url,
                media_id,
            })
        })
        .collect())
}

pub(crate) fn has_4kvdp_download_evidence_schema(legacy_conn: &rusqlite::Connection) -> Result<bool> {
    for table in ["download_item", "media_item_description", "url_description"] {
        let exists = legacy_conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get::<_, i64>(0),
        )? != 0;
        if !exists {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn read_legacy_4kvdp_state_rows(conn: &rusqlite::Connection) -> Result<Vec<Legacy4kvdpStateRow>> {
    let mut stmt = conn.prepare(
        r#"
SELECT
  s.id,
  s.type,
  COALESCE(s.dirname, ''),
  COALESCE(MAX(CASE WHEN m.type = 1 THEN m.value END), ''),
  COALESCE(u.service_name, ''),
  COALESCE(u.url, ''),
  COALESCE(st.state, 1)
FROM downloader_subscription_info s
LEFT JOIN subscription_url_description u ON u.downloader_subscription_info_id = s.id
LEFT JOIN subscription_state st ON st.downloader_subscription_info_id = s.id
LEFT JOIN subscription_metadata m ON m.downloader_subscription_info_id = s.id
GROUP BY s.id, s.type, s.dirname, u.service_name, u.url, st.state
ORDER BY s.id ASC
"#,
    )?;

    let rows = stmt
        .query_map([], |row| {
            Ok(Legacy4kvdpStateRow {
                id: row.get(0)?,
                container_type: row.get(1)?,
                dirname: row.get(2)?,
                title: row.get(3)?,
                service_name: row.get(4)?,
                source_url: row.get(5)?,
                active: row.get::<_, i64>(6)? != 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// A temporary database shaped like the 4KVDP app state; never a real third-party file.
    fn fixture(path: &Path, with_download_evidence: bool) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(
            r#"
CREATE TABLE downloader_subscription_info (id INTEGER PRIMARY KEY, type INTEGER NOT NULL, dirname TEXT, parent_id INTEGER, uuid TEXT);
CREATE TABLE subscription_url_description (downloader_subscription_info_id INTEGER, id INTEGER PRIMARY KEY, type INTEGER, service_name TEXT, url TEXT, handler_name TEXT);
CREATE TABLE subscription_state (downloader_subscription_info_id INTEGER, id INTEGER PRIMARY KEY, state INTEGER);
CREATE TABLE subscription_metadata (downloader_subscription_info_id INTEGER, id INTEGER PRIMARY KEY, type INTEGER, value TEXT);
CREATE TABLE subscription_entries (downloader_subscription_info_id INTEGER, id INTEGER PRIMARY KEY, reference TEXT, status INTEGER);
INSERT INTO downloader_subscription_info VALUES (2, 3, 'D:/Legacy/Playlist Folder', NULL, 'uuid-playlist');
INSERT INTO downloader_subscription_info VALUES (1, 1, 'D:/Legacy/Creator Videos', NULL, 'uuid-sub');
INSERT INTO subscription_url_description VALUES (1, 1, 2, 'youtube', 'https://www.youtube.com/@creator/videos', 'youtube');
INSERT INTO subscription_url_description VALUES (2, 2, 1, 'youtube', 'https://www.youtube.com/playlist?list=PLTEST1234567890', 'youtube');
INSERT INTO subscription_state VALUES (1, 1, 1);
INSERT INTO subscription_state VALUES (2, 2, 0);
INSERT INTO subscription_metadata VALUES (1, 1, 1, 'Creator Videos');
INSERT INTO subscription_metadata VALUES (2, 2, 1, 'Playlist Folder');
INSERT INTO subscription_entries VALUES (2, 1, 'https://youtu.be/BBBB2222BBB', 1);
INSERT INTO subscription_entries VALUES (1, 3, 'https://www.youtube.com/watch?v=CCCC3333CCC', 0);
INSERT INTO subscription_entries VALUES (1, 2, 'https://www.youtube.com/watch?v=AAAA1111AAA', 1);
"#,
        )
        .unwrap();
        if with_download_evidence {
            conn.execute_batch(
                r#"
CREATE TABLE download_item (id INTEGER PRIMARY KEY, filename TEXT, state INTEGER, position INTEGER, timestampNs BIGINT);
CREATE TABLE media_item_description (download_item_id INTEGER NOT NULL, id INTEGER PRIMARY KEY, item_index INTEGER, title TEXT, duration INTEGER, publishing_timestamp INTEGER);
CREATE TABLE url_description (media_item_description_id INTEGER NOT NULL, id INTEGER PRIMARY KEY, type INTEGER, service_name TEXT, url TEXT, handler_name TEXT);
INSERT INTO download_item VALUES (10, 'D:\Legacy\Exact.mp4', 1, 0, 0);
INSERT INTO media_item_description VALUES (10, 20, 0, 'Exact video', 1000, 0);
INSERT INTO url_description VALUES (20, 30, 1, 'youtube', 'https://www.youtube.com/watch?v=EXACT123456', 'youtube');
INSERT INTO download_item VALUES (11, '', 1, 0, 0);
INSERT INTO media_item_description VALUES (11, 21, 0, 'No file', 1000, 0);
INSERT INTO url_description VALUES (21, 31, 1, 'youtube', 'https://www.youtube.com/watch?v=NOFILE12345', 'youtube');
"#,
            )
            .unwrap();
        }
    }

    fn sha256(path: &Path) -> String {
        hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
    }

    #[test]
    fn fourkvdp_reader_handle_returns_what_the_connection_functions_return() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        fixture(&path, true);
        let before = sha256(&path);

        let handle = Legacy4kvdpStateDb::open(&path).unwrap();
        let conn = open_legacy_4kvdp_state_db(&path).unwrap();
        let rows = handle.state_rows().unwrap();
        assert_eq!(format!("{rows:?}"), format!("{:?}", read_legacy_4kvdp_state_rows(&conn).unwrap()));
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(rows[0].title, "Creator Videos");
        assert_eq!(rows[0].source_url, "https://www.youtube.com/@creator/videos");
        assert_eq!((rows[0].container_type, rows[0].active), (1, true));
        assert_eq!((rows[1].container_type, rows[1].active), (3, false));

        assert!(handle.has_download_evidence_schema().unwrap());
        assert!(has_4kvdp_download_evidence_schema(&conn).unwrap());
        let evidence = handle.download_evidence().unwrap();
        assert_eq!(format!("{evidence:?}"), format!("{:?}", read_4kvdp_download_evidence(&conn).unwrap()));
        assert_eq!(evidence.len(), 1, "an evidence row without a file name is skipped");
        assert_eq!(evidence[0].record_key, "10:20:30");
        assert_eq!(evidence[0].media_id, "EXACT123456");

        // The stream is the query the SurrealDB import ran inline: subscription order, then id.
        let mut entries = Vec::new();
        handle.for_each_subscription_entry(|subscription, reference, status| {
            entries.push((subscription, reference, status));
        }).unwrap();
        assert_eq!(entries, [
            (1, "https://www.youtube.com/watch?v=AAAA1111AAA".to_string(), 1),
            (1, "https://www.youtube.com/watch?v=CCCC3333CCC".to_string(), 0),
            (2, "https://youtu.be/BBBB2222BBB".to_string(), 1),
        ]);

        // Read-only: a write through the same connection is refused and the file is unchanged.
        assert!(handle.conn.execute_batch("CREATE TABLE written (value)").is_err());
        drop((handle, conn));
        assert_eq!(sha256(&path), before);
    }

    #[test]
    fn fourkvdp_reader_handle_reports_a_missing_evidence_schema_and_never_creates_a_database() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        fixture(&path, false);
        let handle = Legacy4kvdpStateDb::open(&path).unwrap();
        assert!(!handle.has_download_evidence_schema().unwrap());
        assert!(handle.download_evidence().unwrap().is_empty());

        let missing = directory.path().join("missing.sqlite");
        assert!(Legacy4kvdpStateDb::open(&missing).is_err());
        assert!(!missing.exists());
        let empty = directory.path().join("empty.sqlite");
        std::fs::write(&empty, b"").unwrap();
        let handle = Legacy4kvdpStateDb::open(&empty).unwrap();
        assert!(handle.state_rows().is_err());
        assert!(handle.for_each_subscription_entry(|_, _, _| panic!("no rows")).is_err());
        assert_eq!(std::fs::read(&empty).unwrap(), b"");
    }
}
