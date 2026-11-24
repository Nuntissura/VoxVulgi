use super::*;
use crate::db;

// Only canonical membership determines ownership; stored thumbnail paths are eligibility
// metadata, never filesystem read targets. The read permit ends before cache I/O.
pub fn project(paths: &AppPaths, ids: &[String]) -> Result<Vec<(String, Option<String>)>> {
    let ids = normalized_ids(ids, MAX_PROJECTION_IDS)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let conn = db::open_readonly(paths)?;
    let requested = (0..ids.len()).map(|_| "(?)").collect::<Vec<_>>().join(",");
    let sql = format!(
        r#"
WITH requested(id) AS (VALUES {requested}), ranked AS (
 SELECT m.source_subscription_id, l.id,
 ROW_NUMBER() OVER (PARTITION BY m.source_subscription_id ORDER BY l.created_at_ms DESC,l.id ASC) AS position
 FROM requested r
 CROSS JOIN youtube_subscription s ON s.id=r.id
 CROSS JOIN media_source_membership m INDEXED BY idx_media_source_membership_subscription_service_media
   ON m.source_subscription_id=s.id AND m.service='youtube'
 JOIN media_source_identity i ON i.service=m.service AND i.media_id=m.media_id
 JOIN library_item l ON l.id=i.library_item_id
 WHERE l.file_status='available' AND l.thumbnail_path IS NOT NULL AND TRIM(l.thumbnail_path)<>''
)
SELECT r.id, ranked.id FROM requested r LEFT JOIN ranked
 ON ranked.source_subscription_id=r.id AND ranked.position=1
"#
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_uses_canonical_membership_and_available_newest_item() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(temp.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute_batch("INSERT INTO youtube_subscription(id,title,source_url,folder_map,created_at_ms,updated_at_ms) VALUES('source','source','https://example.test/source','source',1,1);
INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path,thumbnail_path,file_status) VALUES
('old',1,'url','a','a','unreachable-media','unreachable-cache','available'),
('new',2,'url','b','b','unreachable-media','unreachable-cache','available'),
('deleted',3,'url','c','c','unreachable-media','unreachable-cache','deleted'),
('wrong-provider',4,'url','d','d','unreachable-media','unreachable-cache','available');").unwrap();
            for (id, service) in [
                ("old", "youtube"),
                ("new", "youtube"),
                ("deleted", "youtube"),
                ("wrong-provider", "instagram"),
            ] {
                conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES(?1,?2,?2,?2,1,1)",rusqlite::params![service,id]).unwrap();
                conn.execute("INSERT INTO media_source_membership(service,media_id,source_subscription_id,source_kind,source_url_snapshot,source_title_snapshot,evidence_kind,created_at_ms,updated_at_ms) VALUES(?1,?2,'source','channel','','','test',1,1)",rusqlite::params![service,id]).unwrap();
            }
        }
        let rows = project(&paths, &["source".into(), "unknown".into()]).unwrap();
        assert_eq!(
            rows,
            vec![
                ("source".into(), Some("new".into())),
                ("unknown".into(), None)
            ]
        );
        assert!(project(&paths, &vec!["a".into(); 101]).is_err());
    }
}
