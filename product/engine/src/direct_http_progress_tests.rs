use super::*;
use std::io::{Read, Write};

#[test]
fn wp0343_direct_http_requeues_only_exact_media_after_short_body() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().join("state"));
    db::ensure_schema(&paths).unwrap();
    let job = enqueue(&paths, JobType::DownloadDirectUrl, "{}".into()).unwrap();
    let fixture = directory.path().join("fixture.mp4");
    let mut ffmpeg = cmd::command(paths.ffmpeg_cmd());
    ffmpeg.args([
        "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "color=s=32x32:d=0.2",
        "-c:v", "mpeg4", "-movflags", "+faststart",
    ]).arg(&fixture);
    let generated = cmd::run_owned_output(&mut ffmpeg, Duration::from_secs(15), || false).unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    let media = std::fs::read(&fixture).unwrap();
    let destination = directory.path().join("downloads");

    for (payload, exact_target, should_retry) in [
        (media.clone(), true, true),
        (media, false, false),
        (b"<html><body>Sign in to continue</body></html>".to_vec(), true, false),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/clip.mp4", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let (mut socket, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("Fixture accept failed: {error}"),
                }
            };
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len() + 128).unwrap();
            socket.write_all(&payload).unwrap();
        });
        let error = download_direct_media_asset(
            &paths, &url, exact_target, &job.id, None, destination.to_str(), None,
        ).unwrap_err();
        server.join().unwrap();
        assert_eq!(matches!(error, EngineError::RetryableVerifiedMedia(_)), should_retry, "{error}");
    }
    assert_eq!(std::fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn wp0341_direct_http_real_stream_reports_moving_bytes_and_unknown_length_truthfully() {
    for known_length in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("state"));
        db::ensure_schema(&paths).unwrap();
        let output = directory.path().join("outputs");
        std::fs::create_dir_all(&output).unwrap();
        let conn = db::write_context(&paths).unwrap();
        conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,track) VALUES('stream','download_direct_url','running',0.05,'{}',1,'','other_video')",[]).unwrap();
        drop(conn);
        let payload = hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/pixel.png", listener.local_addr().unwrap());
        let served = payload.clone();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nConnection: close\r\n"
            )
            .unwrap();
            if known_length {
                write!(socket, "Content-Length: {}\r\n", served.len()).unwrap();
            }
            socket.write_all(b"\r\n").unwrap();
            for chunk in served.chunks(3) {
                socket.write_all(chunk).unwrap();
                socket.flush().unwrap();
                std::thread::sleep(Duration::from_millis(60));
            }
        });
        let download_paths = paths.clone();
        let worker = std::thread::spawn(move || {
            download_direct_media_asset(
                &download_paths,
                &url,
                true,
                "stream",
                None,
                output.to_str(),
                None,
            )
        });
        let mut received = std::collections::BTreeSet::new();
        let mut phases = std::collections::HashSet::new();
        while !worker.is_finished() {
            if let Some(activity) = crate::job_activity::get(&paths, "stream") {
                phases.insert(activity.phase.clone());
                if activity.phase == "downloading" {
                    assert_eq!(
                        activity.total_bytes,
                        known_length.then_some(payload.len() as f64)
                    );
                    if let Some(bytes) = activity
                        .downloaded_bytes
                        .filter(|bytes| *bytes > 0.0 && *bytes < payload.len() as f64)
                    {
                        received.insert(bytes as u64);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let downloaded = worker.join().unwrap().unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(downloaded).unwrap(), payload);
        assert!(
            received.len() >= 2,
            "actual intermediate byte counts: {received:?}"
        );
        assert!(phases.contains("downloading"));
        let finished = crate::job_activity::get(&paths, "stream").unwrap();
        assert_eq!(finished.phase, "processing");
        assert_eq!(finished.downloaded_bytes, None);
        assert_eq!(finished.total_bytes, None);
        let conn = db::open_readonly(&paths).unwrap();
        let progress: f64 = conn
            .query_row("SELECT progress FROM job WHERE id='stream'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(
            (progress - 0.05).abs() < 0.0001,
            "byte telemetry must not write synthetic database percentages per chunk"
        );
    }
}
