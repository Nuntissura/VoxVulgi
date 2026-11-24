use crate::{db, library::{library_item_from_row, LibraryItem}, paths::AppPaths, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct WorkspacePage {
    pub items: Vec<LibraryItem>,
    pub total: usize,
}

pub fn query_page(paths: &AppPaths, offset: usize, limit: usize) -> Result<WorkspacePage> {
    let conn = db::open_readonly(paths)?;
    let transaction = conn.unchecked_transaction()?;
    let page = query_in_snapshot(&transaction, offset, limit)?;
    transaction.commit()?;
    Ok(page)
}

fn query_in_snapshot(conn: &rusqlite::Connection, offset: usize, limit: usize) -> Result<WorkspacePage> {
    let total = conn.query_row(
        "SELECT COUNT(*) FROM localization_workspace_item w JOIN library_item li ON li.id=w.item_id",
        [], |row| row.get::<_, i64>(0),
    )?;
    let mut statement = conn.prepare(
        "SELECT li.id,li.created_at_ms,li.source_type,li.source_uri,li.title,li.media_path,         li.duration_ms,li.width,li.height,li.container,li.video_codec,li.audio_codec,li.thumbnail_path          FROM localization_workspace_item w JOIN library_item li ON li.id=w.item_id          ORDER BY w.selected_at_ms DESC,li.created_at_ms DESC,li.id DESC LIMIT ?1 OFFSET ?2",
    )?;
    let items = statement.query_map(
        rusqlite::params![limit.clamp(1, 500) as i64, offset.min(i64::MAX as usize) as i64],
        library_item_from_row,
    )?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(WorkspacePage { items, total: total.max(0) as usize })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_workspace_ranges_have_stable_order_without_file_access() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE library_item(id TEXT PRIMARY KEY,created_at_ms INTEGER,source_type TEXT,source_uri TEXT,title TEXT,media_path TEXT,duration_ms INTEGER,width INTEGER,height INTEGER,container TEXT,video_codec TEXT,audio_codec TEXT,thumbnail_path TEXT); CREATE TABLE localization_workspace_item(item_id TEXT PRIMARY KEY,selected_at_ms INTEGER);").unwrap();
        for index in 0..1207 {
            let id = format!("item-{index:04}");
            conn.execute("INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES(?1,1,'local','',?1,'missing-media')", [&id]).unwrap();
            conn.execute("INSERT INTO localization_workspace_item VALUES(?1,1)", [&id]).unwrap();
        }
        let mut ids = Vec::new();
        for offset in [0, 500, 1000] {
            let page = query_in_snapshot(&conn, offset, 500).unwrap();
            assert_eq!(page.total, 1207);
            ids.extend(page.items.into_iter().map(|item| item.id));
        }
        assert_eq!(ids.len(), 1207);
        assert_eq!(ids.first().unwrap(), "item-1206");
        assert_eq!(ids.last().unwrap(), "item-0000");
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 1207);
        assert!(query_in_snapshot(&conn, 1400, 500).unwrap().items.is_empty());
    }
}
