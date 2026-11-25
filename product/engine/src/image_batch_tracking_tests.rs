use super::*;

struct Tracker {
    admission: ImageAdmission,
    refuse_write: bool,
    refuse_finalize: bool,
    finalized: bool,
    replace_output: bool,
}

impl ImageAcquisition for Tracker {
    fn admit_candidate(&mut self, _: &str, _: &[String]) -> Result<ImageAdmission> {
        Ok(self.admission)
    }
    fn admit_variant(&mut self, _: &str) -> Result<ImageAdmission> {
        Ok(self.admission)
    }
    fn before_write(&mut self, _: &str) -> Result<()> {
        if self.refuse_write {
            Err(EngineError::InstallFailed(
                "canceled before image write".into(),
            ))
        } else {
            Ok(())
        }
    }
    fn finalize(&mut self, _: &str, _: &str, _: &[String], path: &Path) -> Result<()> {
        self.finalized = true;
        if self.replace_output {
            let bytes = std::fs::read(path)?;
            std::fs::rename(path, path.with_extension("original"))?;
            std::fs::write(path, bytes)?;
        }
        if self.refuse_finalize {
            Err(EngineError::InstallFailed(
                "canonical image publication refused".into(),
            ))
        } else {
            Ok(())
        }
    }
    fn abort(&mut self) -> Result<()> {
        Ok(())
    }
}

fn tracker() -> Tracker {
    Tracker {
        admission: ImageAdmission::Acquire,
        refuse_write: false,
        refuse_finalize: false,
        finalized: false,
        replace_output: false,
    }
}

fn image_source() -> (String, Vec<u8>, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/fixture.jpg", listener.local_addr().unwrap());
    let bytes = vec![7_u8; 8192];
    let payload = bytes.clone();
    let thread = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0_u8; 8192];
        socket.read(&mut request).unwrap();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",payload.len()).unwrap();
        socket.write_all(&payload).unwrap();
    });
    (url, bytes, thread)
}

fn candidate(url: &str) -> ImageCandidate {
    ImageCandidate {
        page_url: "https://example.com/gallery".into(),
        urls: vec![url.into()],
        skip_profile: false,
    }
}

#[test]
fn wp0343_image_retry_requires_exact_media_bytes_after_interrupted_transfer() {
    for (prefix, expected_retry) in [
        (b"\xff\xd8\xff\xe0fixture".as_slice(), true),
        (b"<!doctype html><title>Sign in</title>".as_slice(), false),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/fixture.jpg", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n").unwrap();
            socket.write_all(prefix).unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3))).build().into();
        let (status, saved, _, _) = download_candidate_image(
            &agent, &candidate(&url), directory.path(), &mut HashSet::new(), &[], None, &mut tracker(), None,
        ).unwrap();
        server.join().unwrap();
        assert_eq!(matches!(&status, CandidateStatus::Retryable { url: actual, .. } if actual == &url), expected_retry, "{status:?}");
        assert!(saved.is_none());
    }
}

#[test]
fn wp0341_deleted_image_callback_runs_before_any_resource_network_request() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/fixture.jpg", listener.local_addr().unwrap());
    let directory = tempfile::tempdir().unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    tracker.admission = ImageAdmission::Deleted;
    let result = download_candidate_image(
        &agent,
        &candidate(&url),
        directory.path(),
        &mut HashSet::new(),
        &[],
        None,
        &mut tracker,
        None,
    )
    .unwrap();
    assert!(matches!(result.0, CandidateStatus::SkippedDeleted));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn wp0341_image_cancellation_before_write_leaves_no_bytes_or_false_finalization() {
    let (url, _bytes, server) = image_source();
    let directory = tempfile::tempdir().unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    tracker.refuse_write = true;
    let result = download_candidate_image(
        &agent,
        &candidate(&url),
        directory.path(),
        &mut HashSet::new(),
        &[],
        None,
        &mut tracker,
        None,
    );
    server.join().unwrap();
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("canceled before image write"));
    assert!(!tracker.finalized);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn wp0341_image_finalization_failure_removes_only_newly_written_unregistered_bytes() {
    for preexisting in [false, true] {
        let (url, bytes, server) = image_source();
        let directory = tempfile::tempdir().unwrap();
        let digest = hex::encode(Sha256::digest(&bytes));
        let path = directory
            .path()
            .join(format!("fixture_{}.jpg", &digest[..12]));
        if preexisting {
            std::fs::write(&path, &bytes).unwrap();
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
        let mut tracker = tracker();
        tracker.refuse_finalize = true;
        let result = download_candidate_image(
            &agent,
            &candidate(&url),
            directory.path(),
            &mut HashSet::new(),
            &[],
            None,
            &mut tracker,
            None,
        );
        server.join().unwrap();
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("canonical image publication refused"));
        assert_eq!(path.exists(), preexisting);
        if preexisting {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
    }
}

#[test]
fn wp0341_image_output_collision_preserves_existing_file() {
    let (url, bytes, server) = image_source();
    let directory = tempfile::tempdir().unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    let path = directory
        .path()
        .join(format!("fixture_{}.jpg", &digest[..12]));
    std::fs::write(&path, b"unrelated existing bytes").unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    let result = download_candidate_image(
        &agent,
        &candidate(&url),
        directory.path(),
        &mut HashSet::new(),
        &[],
        None,
        &mut tracker,
        None,
    );
    server.join().unwrap();
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("existing file was preserved"));
    assert_eq!(std::fs::read(path).unwrap(), b"unrelated existing bytes");
    assert!(!tracker.finalized);
}


#[cfg(not(feature = "surreal_only"))]
#[test]
fn wp0341_tracked_loop_failed_a_cannot_remove_successful_b_output() {
    use crate::{db, image_library::ImageLibraryAcquisition, paths::AppPaths};
    struct Interleaved {
        first: ImageLibraryAcquisition,
        second: ImageLibraryAcquisition,
        second_url: String,
        blocked: bool,
    }
    impl ImageAcquisition for Interleaved {
        fn admit_candidate(&mut self, page: &str, urls: &[String]) -> Result<ImageAdmission> { self.first.admit_candidate(page, urls) }
        fn admit_variant(&mut self, url: &str) -> Result<ImageAdmission> { self.first.admit_variant(url) }
        fn before_write(&mut self, url: &str) -> Result<()> { self.first.before_write(url) }
        fn finalize(&mut self, _: &str, _: &str, _: &[String], _: &Path) -> Result<()> { unreachable!() }
        fn finalize_guarded(&mut self, _: &str, _: &str, _: &[String], path: &Path, _: &crate::library::PhysicalOutputGuard) -> Result<()> {
            let error = self.second.finalize("https://example.com/b", &self.second_url, &[self.second_url.clone()], path).unwrap_err();
            self.blocked = error.to_string().contains("another transfer");
            Err(EngineError::InstallFailed("A publication failed after B attempted adoption".into()))
        }
        fn cleanup_failed_output(&self, path: &Path) -> Result<bool> { self.first.cleanup_failed_output(path) }
        fn abort(&mut self) -> Result<()> { self.first.abort() }
    }
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().join("app_data"));
    db::ensure_schema(&paths).unwrap();
    let conn = db::write_context(&paths).unwrap();
    for job in ["race-a", "race-b"] {
        conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,track) VALUES(?1,'download_image_batch','running',0,'{}',1,'','image_archive')", [job]).unwrap();
    }
    drop(conn);
    let (url, bytes, server) = image_source();
    let second_url = "https://other.example/fixture.jpg".to_string();
    let mut second = ImageLibraryAcquisition::new(paths.clone(), "race-b".into(), None, None);
    assert_eq!(second.admit_candidate("https://example.com/b", &[second_url.clone()]).unwrap(), ImageAdmission::Acquire);
    let mut acquisition = Interleaved { first: ImageLibraryAcquisition::new(paths.clone(), "race-a".into(), None, None), second, second_url, blocked: false };
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let result = download_candidate_image(&agent, &candidate(&url), directory.path(), &mut HashSet::new(), &[], None, &mut acquisition, None);
    server.join().unwrap();
    assert!(result.unwrap_err().to_string().contains("A publication failed"));
    assert!(acquisition.blocked);
    let digest = hex::encode(Sha256::digest(&bytes));
    let output = directory.path().join(format!("fixture_{}.jpg", &digest[..12]));
    assert!(!output.exists());
    // B retries only after A's guard is released: its successful bytes then remain owned.
    let guard = crate::library::PhysicalOutputGuard::acquire(&output).unwrap();
    write_selected_image(&output, &bytes, &digest).unwrap();
    acquisition.second.finalize_guarded("https://example.com/b", &acquisition.second_url, &[acquisition.second_url.clone()], &output, &guard).unwrap();
    assert!(!acquisition.first.cleanup_failed_output(&output).unwrap());
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
    assert!(crate::library::get_item_by_canonical_media_path(&paths, &output).unwrap().is_some());
}


#[test]
fn wp0341_failed_publication_preserves_replacement_with_identical_bytes() {
    let (url, bytes, server) = image_source();
    let directory = tempfile::tempdir().unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    let output = directory.path().join(format!("fixture_{}.jpg", &digest[..12]));
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    tracker.replace_output = true;
    tracker.refuse_finalize = true;
    let result = download_candidate_image(&agent, &candidate(&url), directory.path(), &mut HashSet::new(), &[], None, &mut tracker, None);
    server.join().unwrap();
    assert!(result.unwrap_err().to_string().contains("bytes preserved"));
    assert_eq!(std::fs::read(output).unwrap(), bytes);
}
