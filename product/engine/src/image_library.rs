use std::collections::HashSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, OptionalExtension};

use crate::image_batch::{ImageAcquisition, ImageAdmission, ImageMemberRetry};
use crate::library::{self, CanonicalMediaSource, DownloadSourceClaim};
use crate::{db, paths::AppPaths, EngineError, Result};

struct ActiveCandidate {
    source: CanonicalMediaSource,
}

pub struct ImageLibraryAcquisition {
    paths: AppPaths,
    job_id: String,
    batch_id: Option<String>,
    subscription_id: Option<String>,
    active: Option<ActiveCandidate>,
}

impl ImageLibraryAcquisition {
    pub fn new(
        paths: AppPaths,
        job_id: String,
        batch_id: Option<String>,
        subscription_id: Option<String>,
    ) -> Self {
        Self {
            paths,
            job_id,
            batch_id,
            subscription_id,
            active: None,
        }
    }

    fn existing_mapping(&self, url: &str) -> Result<Option<(String, Option<String>)>> {
        let Some(source) = library::canonical_media_source(url) else {
            return Err(EngineError::InstallFailed(
                "image candidate has no canonical HTTP identity".into(),
            ));
        };
        let conn = db::open_readonly(&self.paths)?;
        Ok(conn
            .query_row(
                "SELECT canonical_url,library_item_id FROM media_source_identity \
             WHERE (service=?1 AND media_id=?2) OR (service,media_id) IN \
               (SELECT service,media_id FROM media_source_alias WHERE source_url=?3) \
             ORDER BY (library_item_id IS NOT NULL) DESC,canonical_url LIMIT 1",
                params![source.service, source.media_id, url],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    fn register_alias(&mut self, url: &str) -> Result<ImageAdmission> {
        let active = self.active.as_ref().ok_or_else(|| {
            EngineError::InstallFailed("image transfer has no acquired candidate".into())
        })?;
        let Some(variant) = library::canonical_media_source(url) else {
            return Err(EngineError::InstallFailed(
                "image variant has no canonical HTTP identity".into(),
            ));
        };
        let mut conn = db::write_context(&self.paths)?;
        let tx = conn.transaction()?;
        if library::operator_deleted_item_for_source_conn(&tx, url, None)?.is_some() {
            return Ok(ImageAdmission::Deleted);
        }
        let owns_claim: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_source_identity i JOIN job j ON j.id=i.active_job_id \
             WHERE i.service=?1 AND i.media_id=?2 AND i.active_job_id=?3 AND j.status='running')",
            params![active.source.service,active.source.media_id,self.job_id],|row|row.get(0),
        )?;
        if !owns_claim {
            return Err(EngineError::InstallFailed(
                "image transfer claim is no longer running; no file was written".into(),
            ));
        }
        let conflicting: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_source_alias WHERE source_url=?1 AND NOT(service=?2 AND media_id=?3)) \
             OR EXISTS(SELECT 1 FROM media_source_identity WHERE service=?4 AND media_id=?5 \
               AND NOT(service=?2 AND media_id=?3) AND (library_item_id IS NOT NULL OR active_job_id IS NOT NULL))",
            params![url,active.source.service,active.source.media_id,variant.service,variant.media_id],
            |row|row.get(0),
        )?;
        if conflicting {
            return Ok(ImageAdmission::Existing);
        }
        tx.execute(
            "INSERT OR IGNORE INTO media_source_alias(service,media_id,source_url,created_at_ms) VALUES(?1,?2,?3,?4)",
            params![active.source.service,active.source.media_id,url,now_ms()],
        )?;
        tx.commit()?;
        Ok(ImageAdmission::Acquire)
    }

    fn record_existing_subscription_item(
        &self,
        source: &CanonicalMediaSource,
        item: &str,
        state: &str,
    ) -> Result<()> {
        if let Some(subscription) = &self.subscription_id {
            let conn = db::write_context(&self.paths)?;
            conn.execute("UPDATE provider_subscription_item SET state=?1,library_item_id=?2,materialized_at_ms=COALESCE(materialized_at_ms,?3),updated_at_ms=?3 WHERE service=?4 AND subscription_id=?5 AND media_id=?6",
                params![state,item,now_ms(),source.service,subscription,source.media_id])?;
        }
        Ok(())
    }
}

impl ImageAcquisition for ImageLibraryAcquisition {
    fn pending_retries(&self) -> Result<Vec<ImageMemberRetry>> {
        let conn = db::open_readonly(&self.paths)?;
        let mut stmt = conn.prepare(
            "SELECT candidate_key,page_url,urls_json,verified_url,retry_number,not_before_ms,reason
             FROM image_member_retry WHERE job_id=?1 ORDER BY not_before_ms,candidate_key",
        )?;
        let rows = stmt.query_map([&self.job_id], |row| Ok((
            row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?,
            row.get::<_, String>(3)?, row.get::<_, u8>(4)?, row.get::<_, i64>(5)?,
            row.get::<_, String>(6)?,
        )))?;
        rows.map(|row| {
            let (key, page_url, urls_json, verified_url, number, not_before_ms, reason) = row?;
            Ok(ImageMemberRetry {
                key, page_url, urls: serde_json::from_str(&urls_json)?,
                verified_url, number, not_before_ms, reason,
            })
        }).collect()
    }

    fn save_retry(&self, retry: &ImageMemberRetry) -> Result<()> {
        let conn = db::write_context(&self.paths)?;
        conn.execute(
            "INSERT INTO image_member_retry(job_id,candidate_key,page_url,urls_json,verified_url,retry_number,not_before_ms,reason)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8 WHERE EXISTS (SELECT 1 FROM job WHERE id=?1 AND status='running')
             ON CONFLICT(job_id,candidate_key) DO UPDATE SET retry_number=excluded.retry_number,
               not_before_ms=excluded.not_before_ms,reason=excluded.reason
             WHERE image_member_retry.retry_number < excluded.retry_number",
            params![self.job_id,retry.key,retry.page_url,serde_json::to_string(&retry.urls)?,
                retry.verified_url,retry.number,retry.not_before_ms,retry.reason],
        )?;
        Ok(())
    }

    fn show_retry(&self, retry: &ImageMemberRetry) -> Result<()> {
        let conn = db::write_context(&self.paths)?;
        let message = format!("[media-retry:{}:{}:2] {}", retry.not_before_ms, retry.number, retry.reason);
        conn.execute("UPDATE job SET error=?1 WHERE id=?2 AND status='running'", params![message,self.job_id])?;
        Ok(())
    }

    fn finish_retry(&self, key: &str) -> Result<()> {
        let mut conn = db::write_context(&self.paths)?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM image_member_retry WHERE job_id=?1 AND candidate_key=?2", params![self.job_id,key])?;
        tx.execute("UPDATE job SET error=NULL WHERE id=?1 AND status='running' AND error LIKE '[media-retry:%'", [&self.job_id])?;
        tx.commit()?;
        Ok(())
    }

    fn retry_allowed(&self) -> Result<bool> {
        Ok(!crate::jobs::get_queue_control(&self.paths)?.paused)
    }

    fn admit_candidate(&mut self, page_url: &str, urls: &[String]) -> Result<ImageAdmission> {
        if self.active.is_some() {
            return Err(EngineError::InstallFailed(
                "previous image claim has not been settled".into(),
            ));
        }
        if urls.is_empty() || urls.len() > 128 {
            return Err(EngineError::InstallFailed(
                "image candidate must have between 1 and 128 variants".into(),
            ));
        }
        let mut canonical_url = urls[0].clone();
        let mut known_items = HashSet::new();
        let mut found_linked = false;
        let mut deleted_item = None;
        for url in urls {
            if let Some(item) = library::operator_deleted_item_for_source(&self.paths, url, None)? {
                deleted_item = Some(item);
            }
            if let Some((known_url, item)) = self.existing_mapping(url)? {
                if let Some(item) = item {
                    known_items.insert(item);
                    canonical_url = known_url;
                    found_linked = true;
                } else if !found_linked {
                    canonical_url = known_url;
                }
            }
        }
        if known_items.len() > 1 {
            return Err(EngineError::InstallFailed(
                "image variants resolve to different canonical library items; no transfer started"
                    .into(),
            ));
        }
        let source = library::canonical_media_source(&canonical_url)
            .ok_or_else(|| EngineError::InstallFailed("image has no canonical identity".into()))?;
        if let Some(subscription) = &self.subscription_id {
            library::record_provider_subscription_discovery(
                &self.paths,
                &canonical_url,
                subscription,
                page_url,
                page_url,
                None,
                None,
            )?;
        }
        if let Some(item) = deleted_item {
            self.record_existing_subscription_item(&source, &item, "operator_deleted")?;
            return Ok(ImageAdmission::Deleted);
        }
        let origin = if self.subscription_id.is_some() {
            "subscription"
        } else {
            "single"
        };
        match library::claim_download_source(
            &self.paths,
            &canonical_url,
            &self.job_id,
            false,
            false,
            origin,
            self.subscription_id.as_deref(),
        )? {
            DownloadSourceClaim::Claimed => {}
            DownloadSourceClaim::OperatorDeleted(item) => {
                self.record_existing_subscription_item(&source, &item, "operator_deleted")?;
                return Ok(ImageAdmission::Deleted);
            }
            DownloadSourceClaim::Present(item) => {
                self.record_existing_subscription_item(&source, &item, "materialized")?;
                return Ok(ImageAdmission::Existing);
            }
            DownloadSourceClaim::Active(_) | DownloadSourceClaim::Missing(_) => {
                return Ok(ImageAdmission::Existing)
            }
        }
        self.active = Some(ActiveCandidate { source });
        for url in urls {
            let admission = self.register_alias(url)?;
            if admission != ImageAdmission::Acquire {
                return Ok(admission);
            }
        }
        Ok(ImageAdmission::Acquire)
    }

    fn admit_variant(&mut self, url: &str) -> Result<ImageAdmission> {
        self.register_alias(url)
    }

    fn before_write(&mut self, url: &str) -> Result<()> {
        match self.register_alias(url)? {
            ImageAdmission::Acquire => Ok(()),
            ImageAdmission::Deleted => Err(EngineError::InstallFailed(
                "operator_deleted: image was suppressed before file write".into(),
            )),
            ImageAdmission::Existing => Err(EngineError::InstallFailed(
                "image variant is owned by another canonical transfer; no file was written".into(),
            )),
        }
    }

    fn finalize(
        &mut self,
        _page_url: &str,
        url: &str,
        _urls: &[String],
        path: &Path,
    ) -> Result<()> {
        let guard = library::PhysicalOutputGuard::acquire(path)?;
        self.finalize_guarded(_page_url, url, _urls, path, &guard)
    }

    fn finalize_guarded(&mut self, _page_url: &str, url: &str, _urls: &[String], path: &Path, guard: &library::PhysicalOutputGuard) -> Result<()> {
        self.before_write(url)?;
        let active = self.active.as_ref().ok_or_else(|| {
            EngineError::InstallFailed("image transfer has no acquired candidate".into())
        })?;
        library::import_downloaded_file_with_lineage_guarded(
            &self.paths,
            path,
            &active.source.canonical_url,
            "unspecified",
            "image_archive",
            now_ms(),
            library::DownloadedFileLineageInput {
                source_job_id: self.job_id.clone(),
                source_job_attempt_no: None,
                source_batch_id: self.batch_id.clone(),
                source_subscription_id: self.subscription_id.clone(),
                classification: library::DownloadLineageClassification {
                    service: active.source.service.clone(),
                    origin_kind: if self.subscription_id.is_some() {
                        "subscription"
                    } else {
                        "single"
                    }
                    .into(),
                    work_track: "image_archive".into(),
                },
            },
            guard,
        )?;
        self.active = None;
        Ok(())
    }

    fn cleanup_failed_output(&self, path: &Path) -> Result<bool> {
        Ok(library::get_item_by_canonical_media_path(&self.paths, path)?.is_none())
    }

    fn abort(&mut self) -> Result<()> {
        let Some(active) = self.active.as_ref() else {
            return Ok(());
        };
        let conn = db::write_context(&self.paths)?;
        conn.execute(
            "UPDATE media_source_identity SET active_job_id=NULL, \
             repair_state=CASE WHEN library_item_id IN (SELECT id FROM library_item WHERE file_status IN ('operator_deleted','delete_pending')) THEN 'operator_deleted' ELSE 'ready' END, \
             updated_at_ms=?1 WHERE service=?2 AND media_id=?3 AND active_job_id=?4",
            params![now_ms(),active.source.service,active.source.media_id,self.job_id],
        )?;
        self.active = None;
        Ok(())
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, AppPaths) {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("app_data"));
        db::ensure_schema(&paths).unwrap();
        let conn = db::open(&paths).unwrap();
        for id in ["batch-one", "batch-two"] {
            conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,track,batch_id) VALUES(?1,'download_image_batch','running',0,'{}',1,'','image_archive','batch-group')",[id]).unwrap();
        }
        (directory, paths)
    }

    fn seed_linked_item(paths: &AppPaths, id: &str, source: &str, file: &Path) {
        std::fs::write(file, b"disposable image").unwrap();
        let identity = library::canonical_media_source(source).unwrap();
        let conn = db::open(paths).unwrap();
        conn.execute("INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES(?1,1,'url_direct',?2,?1,?3)",params![id,source,file.to_string_lossy()]).unwrap();
        conn.execute(
            "UPDATE media_source_identity SET library_item_id=?1 WHERE service=?2 AND media_id=?3",
            params![id, identity.service, identity.media_id],
        )
        .unwrap();
    }

    #[test]
    fn wp0341_image_variants_share_one_claim_and_other_batches_cannot_acquire() {
        let (_directory, paths) = fixture();
        let urls = vec![
            "https://example.com/thumbnail.jpg".into(),
            "https://cdn.example.com/full.jpg".into(),
        ];
        let mut first = ImageLibraryAcquisition::new(
            paths.clone(),
            "batch-one".into(),
            Some("batch-group".into()),
            Some("source-one".into()),
        );
        assert_eq!(
            first
                .admit_candidate("https://example.com/gallery", &urls)
                .unwrap(),
            ImageAdmission::Acquire
        );
        assert_eq!(
            first.admit_variant(&urls[1]).unwrap(),
            ImageAdmission::Acquire
        );
        let mut second = ImageLibraryAcquisition::new(
            paths.clone(),
            "batch-two".into(),
            None,
            Some("source-two".into()),
        );
        assert_eq!(
            second
                .admit_candidate("https://example.com/another-gallery", &[urls[1].clone()])
                .unwrap(),
            ImageAdmission::Existing
        );
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM media_source_identity", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM media_source_alias", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM media_source_membership", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            2
        );
        drop(conn);
        first.abort().unwrap();
        assert_eq!(
            second
                .admit_candidate("https://example.com/another-gallery", &[urls[1].clone()])
                .unwrap(),
            ImageAdmission::Acquire
        );
        second.abort().unwrap();
    }

    #[test]
    fn wp0341_image_delete_during_slow_transfer_refuses_running_then_prevents_late_write() {
        let (directory, paths) = fixture();
        let source = "https://example.com/selected.jpg";
        let file = directory.path().join("selected.jpg");
        let mut acquisition =
            ImageLibraryAcquisition::new(paths.clone(), "batch-one".into(), None, None);
        assert_eq!(
            acquisition
                .admit_candidate("https://example.com/gallery", &[source.into()])
                .unwrap(),
            ImageAdmission::Acquire
        );
        seed_linked_item(&paths, "selected", source, &file);
        let (entered, waiting) = std::sync::mpsc::channel();
        let (release, continue_download) = std::sync::mpsc::channel();
        let (done, completed) = std::sync::mpsc::channel();
        let worker_file = file.clone();
        let worker = std::thread::spawn(move || {
            entered.send(()).unwrap();
            continue_download.recv().unwrap();
            let allowed = acquisition.before_write(source);
            if allowed.is_ok() {
                std::fs::write(&worker_file, b"late bytes").unwrap();
            }
            acquisition.abort().unwrap();
            done.send(allowed.is_ok()).unwrap();
        });
        waiting
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
        let refused = library::delete_library_item_files(
            &paths,
            &["selected".into()],
            "permanent",
            "operator",
        )
        .unwrap();
        assert_eq!(refused.failed, 1);
        assert!(file.exists());
        let conn = db::open(&paths).unwrap();
        conn.execute("UPDATE job SET status='canceled' WHERE id='batch-one'", [])
            .unwrap();
        drop(conn);
        let deleted = library::delete_library_item_files(
            &paths,
            &["selected".into()],
            "permanent",
            "operator",
        )
        .unwrap();
        assert_eq!(deleted.deleted, 1);
        release.send(()).unwrap();
        assert!(!completed
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap());
        worker.join().unwrap();
        assert!(
            !file.exists(),
            "delayed callback must not recreate deleted bytes"
        );
        let mut next = ImageLibraryAcquisition::new(
            paths.clone(),
            "batch-two".into(),
            None,
            Some("new-source".into()),
        );
        assert_eq!(
            next.admit_candidate("https://example.com/new-gallery", &[source.into()])
                .unwrap(),
            ImageAdmission::Deleted
        );
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(conn.query_row("SELECT library_item_id FROM provider_subscription_item WHERE subscription_id='new-source'",[],|row|row.get::<_,String>(0)).unwrap(),"selected");
    }

    #[test]
    fn wp0341_image_abort_releases_only_selected_resource_not_other_batch_claims() {
        let (_directory, paths) = fixture();
        let mut first = ImageLibraryAcquisition::new(paths.clone(), "batch-one".into(), None, None);
        let mut second =
            ImageLibraryAcquisition::new(paths.clone(), "batch-two".into(), None, None);
        first
            .admit_candidate(
                "https://example.com/gallery",
                &["https://example.com/one.jpg".into()],
            )
            .unwrap();
        second
            .admit_candidate(
                "https://example.com/gallery",
                &["https://example.com/two.jpg".into()],
            )
            .unwrap();
        first.abort().unwrap();
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(conn.query_row("SELECT active_job_id FROM media_source_identity WHERE canonical_url='https://example.com/two.jpg'",[],|row|row.get::<_,String>(0)).unwrap(),"batch-two");
        drop(conn);
        second.abort().unwrap();
    }

    #[test]
    fn wp0341_image_finalize_retains_canonical_library_lineage_and_multiple_source_memberships() {
        let (directory, paths) = fixture();
        let source = "https://example.com/finished.jpg";
        let variant = "https://cdn.example.com/finished-original.jpg";
        let page = "https://example.com/first-gallery";
        let output = directory.path().join("finished.jpg");
        let mut first = ImageLibraryAcquisition::new(
            paths.clone(),
            "batch-one".into(),
            Some("batch-group".into()),
            Some("source-one".into()),
        );
        assert_eq!(
            first
                .admit_candidate(page, &[source.into(), variant.into()])
                .unwrap(),
            ImageAdmission::Acquire
        );
        std::fs::write(
            &output,
            b"disposable image bytes; missing image tools are tolerated",
        )
        .unwrap();
        first.before_write(variant).unwrap();
        first
            .finalize(page, variant, &[source.into(), variant.into()], &output)
            .unwrap();
        let conn = db::open_readonly(&paths).unwrap();
        let record: (String, String, String, String, String, String, String) = conn.query_row(
            "SELECT li.id,li.source_uri,l.source_job_id,l.source_batch_id,l.source_subscription_id,l.work_track,p.source_url \
             FROM library_item li JOIN library_download_lineage l ON l.item_id=li.id \
             JOIN ingest_provenance p ON p.item_id=li.id",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?)),
        ).unwrap();
        assert_eq!(
            (&*record.1, &*record.2, &*record.3, &*record.4, &*record.5, &*record.6),
            (
                source,
                "batch-one",
                "batch-group",
                "source-one",
                "image_archive",
                source
            )
        );
        assert_eq!(conn.query_row("SELECT source_url_snapshot FROM media_source_membership WHERE source_subscription_id='source-one'",[],|row|row.get::<_,String>(0)).unwrap(),page);
        assert_eq!(conn.query_row("SELECT library_item_id FROM provider_subscription_item WHERE subscription_id='source-one'",[],|row|row.get::<_,String>(0)).unwrap(),record.0);
        drop(conn);
        let mut second = ImageLibraryAcquisition::new(
            paths.clone(),
            "batch-two".into(),
            None,
            Some("source-two".into()),
        );
        assert_eq!(
            second
                .admit_candidate("https://example.com/second-gallery", &[variant.into()])
                .unwrap(),
            ImageAdmission::Existing
        );
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM library_item", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM media_source_membership", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            2
        );
        assert_eq!(conn.query_row("SELECT library_item_id FROM provider_subscription_item WHERE subscription_id='source-two'",[],|row|row.get::<_,String>(0)).unwrap(),record.0);
        assert!(output.exists());
    }
    #[test]
    fn wp0341_distinct_image_sources_share_one_physical_owner_and_tombstone() {
        let (directory, paths) = fixture();
        let output = directory.path().join("same_basename_same_digest.jpg");
        std::fs::write(&output, b"same image bytes").unwrap();
        for (job, subscription, source) in [
            ("batch-one", "first-gallery", "https://one.example/image.jpg"),
            ("batch-two", "second-gallery", "https://two.example/image.jpg"),
        ] {
            let mut acquisition = ImageLibraryAcquisition::new(paths.clone(), job.into(), None, Some(subscription.into()));
            assert_eq!(acquisition.admit_candidate(source, &[source.into()]).unwrap(), ImageAdmission::Acquire);
            acquisition.finalize(source, source, &[source.into()], &output).unwrap();
        }
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM library_item", [], |row| row.get::<_,i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(DISTINCT library_item_id) FROM media_source_identity", [], |row| row.get::<_,i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM media_source_membership", [], |row| row.get::<_,i64>(0)).unwrap(), 2);
        let item: String = conn.query_row("SELECT id FROM library_item", [], |row| row.get(0)).unwrap();
        drop(conn);
        let conn = db::write_context(&paths).unwrap();
        conn.execute("UPDATE library_item SET file_status='operator_deleted' WHERE id=?1", [&item]).unwrap();
        drop(conn);
        for source in ["https://one.example/image.jpg", "https://two.example/image.jpg"] {
            assert_eq!(library::operator_deleted_item_for_source(&paths, source, None).unwrap().as_deref(), Some(item.as_str()));
        }
    }

    #[test]
    fn wp0341_physical_output_guard_excludes_competing_finalize_until_release() {
        let (directory, paths) = fixture();
        let output = directory.path().join("shared.jpg");
        std::fs::write(&output, b"owned bytes").unwrap();
        let source = "https://example.com/second.jpg";
        let mut second = ImageLibraryAcquisition::new(paths.clone(), "batch-two".into(), None, None);
        second.admit_candidate(source, &[source.into()]).unwrap();
        let guard = library::PhysicalOutputGuard::acquire(&output).unwrap();
        assert!(second.finalize(source, source, &[source.into()], &output).unwrap_err().to_string().contains("another transfer"));
        assert!(second.cleanup_failed_output(&output).unwrap());
        drop(guard);
        second.finalize(source, source, &[source.into()], &output).unwrap();
        assert!(!second.cleanup_failed_output(&output).unwrap());
        assert_eq!(std::fs::read(&output).unwrap(), b"owned bytes");
    }

    #[test]
    fn wp0341_image_import_reuses_historical_root_alias_physical_owner() {
        let (directory, paths) = fixture();
        let actual_root = directory.path().join("actual");
        std::fs::create_dir_all(&actual_root).unwrap();
        let output = actual_root.join("shared.jpg");
        std::fs::write(&output, b"same image bytes").unwrap();
        let first_source = "https://first.example/image.jpg";
        let mut first = ImageLibraryAcquisition::new(paths.clone(), "batch-one".into(), None, None);
        first.admit_candidate(first_source, &[first_source.into()]).unwrap();
        first.finalize(first_source, first_source, &[first_source.into()], &output).unwrap();
        let historical_root = directory.path().join("old");
        let conn = db::write_context(&paths).unwrap();
        conn.execute("UPDATE library_item SET media_path=?1", [historical_root.join("shared.jpg").to_string_lossy().as_ref()]).unwrap();
        drop(conn);
        let mut aliases = crate::root_rebind::RootAliasesConfig::default();
        aliases.aliases.push(crate::root_rebind::RootAliasRecord { id:"test-alias".into(), from_root:historical_root.to_string_lossy().into(), to_root:actual_root.to_string_lossy().into(), verified_at_ms:1, status:"active".into(), receipt_path:"test".into() });
        std::fs::write(paths.root_aliases_config_path(), serde_json::to_vec(&aliases).unwrap()).unwrap();
        let second_source = "https://second.example/image.jpg";
        let mut second = ImageLibraryAcquisition::new(paths.clone(), "batch-two".into(), None, None);
        second.admit_candidate(second_source, &[second_source.into()]).unwrap();
        second.finalize(second_source, second_source, &[second_source.into()], &output).unwrap();
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM library_item", [], |row| row.get::<_,i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(DISTINCT library_item_id) FROM media_source_identity", [], |row| row.get::<_,i64>(0)).unwrap(), 1);
    }

}
