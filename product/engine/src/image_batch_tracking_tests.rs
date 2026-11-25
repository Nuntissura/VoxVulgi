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
