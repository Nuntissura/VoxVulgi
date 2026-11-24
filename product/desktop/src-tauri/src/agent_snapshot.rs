//! Explicit viewport capture; legacy full-content capture remains in the caller.
use super::*;
use base64::Engine as _;
use std::sync::atomic::AtomicU8;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 8_000_000;
const WAIT: Duration = Duration::from_secs(30);
const QUEUED: u8 = 0;
const ADMITTED: u8 = 1;
const READY: u8 = 2;
const CANCELLED: u8 = 3;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn validate_component(value: &str) -> Result<(), String> {
    if value.is_empty() { return Ok(()); }
    let stem = value.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| stem.strip_prefix(*prefix).is_some_and(|suffix|
            matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")));
    if matches!(value, "." | "..") || value.ends_with('.') || value.ends_with(' ')
        || value.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        || device || value.encode_utf16().count() > 128
    { return Err("viewport_invalid_path_component".into()); }
    Ok(())
}

struct Flight { state: AtomicU8, deadline: Instant }
impl Flight {
    fn admit(&self) -> bool {
        Instant::now() < self.deadline && self.state.compare_exchange(QUEUED, ADMITTED, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
    fn complete(&self) -> bool {
        if Instant::now() >= self.deadline { self.cancel(); return false; }
        self.state.compare_exchange(ADMITTED, READY, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
    fn cancel(&self) { self.state.store(CANCELLED, Ordering::Release); }
    fn publishable(&self) -> bool { self.state.load(Ordering::Acquire) == READY && Instant::now() < self.deadline }
}
static ACTIVE: OnceLock<Mutex<Option<Arc<Flight>>>> = OnceLock::new();
fn active() -> &'static Mutex<Option<Arc<Flight>>> { ACTIVE.get_or_init(|| Mutex::new(None)) }
fn release(flight: &Arc<Flight>) {
    let mut current = active().lock().unwrap_or_else(|p| p.into_inner());
    if current.as_ref().is_some_and(|value| Arc::ptr_eq(value, flight)) { *current = None; }
}
fn deliver(flight: &Arc<Flight>, send: &std::sync::mpsc::SyncSender<Result<String,String>>, response: Result<String,String>) {
    if flight.complete() { let _ = send.try_send(response); }
    else if flight.state.load(Ordering::Acquire) == CANCELLED { release(flight); }
}

fn decode_png(response: &str) -> Result<Vec<u8>, String> {
    // Limit JSON before serde/base64 allocation; the COM wrapper already owns its string.
    if response.len() > (MAX_BYTES.div_ceil(3) * 4) + 1024 { return Err("viewport_response_too_large".into()); }
    let value: serde_json::Value = serde_json::from_str(response).map_err(|_| "viewport_invalid_json")?;
    let object = value.as_object().ok_or("viewport_invalid_response")?;
    if object.len() != 1 { return Err("viewport_invalid_response".into()); }
    let encoded = object.get("data").and_then(|v| v.as_str()).ok_or("viewport_missing_png")?;
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 { return Err("viewport_png_too_large".into()); }
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| "viewport_invalid_base64")?;
    if bytes.len() > MAX_BYTES || bytes.len() < 33 || &bytes[..8] != PNG
        || bytes[8..12] != 13u32.to_be_bytes() || &bytes[12..16] != b"IHDR"
    { return Err("viewport_invalid_png".into()); }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("viewport_pixel_limit".into());
    }
    // Decode on the bridge worker, not on the WebView thread; validate actual PNG data/CRC.
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&bytes));
    decoder.set_limits(png::Limits { bytes: MAX_BYTES });
    let mut reader = decoder.read_info().map_err(|_| "viewport_invalid_png")?;
    if reader.output_buffer_size() > MAX_BYTES { return Err("viewport_decoded_pixels_too_large".into()); }
    let mut pixels = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut pixels).map_err(|_| "viewport_invalid_png")?;
    Ok(bytes)
}

fn publish(path: &std::path::Path, bytes: &[u8], flight: &Flight) -> Result<(), String> {
    let temporary = path.with_extension(format!("{}.pending", uuid::Uuid::new_v4()));
    publish_to_temp(path, &temporary, bytes, flight)
}

fn publish_to_temp(path: &std::path::Path, temporary: &std::path::Path, bytes: &[u8], flight: &Flight) -> Result<(), String> {
    use std::io::Write;
    if !flight.publishable() { return Err("viewport_expired_before_publish".into()); }
    let mut created = false;
    let result = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)
            .map_err(|_| "viewport_create_failed")?;
        created = true;
        file.write_all(bytes).map_err(|_| "viewport_write_failed")?;
        file.sync_all().map_err(|_| "viewport_flush_failed")?;
        drop(file);
        if std::fs::read(&temporary).map_err(|_| "viewport_readback_failed")? != bytes {
            return Err("viewport_readback_mismatch");
        }
        if !flight.publishable() { return Err("viewport_expired_before_publish"); }
        // Same-directory hard link atomically publishes the complete file and refuses collisions.
        std::fs::hard_link(&temporary, path).map_err(|_| "viewport_publish_failed")?;
        Ok(())
    })();
    if created { let _ = std::fs::remove_file(&temporary); }
    result.map_err(str::to_owned)
}

pub(super) fn execute(subfolder: &str, label: &str) -> Result<String, (&'static str, String)> {
    validate_component(subfolder).and_then(|()| validate_component(label))
        .map_err(|error| ("400 Bad Request", error))?;
    #[cfg(not(target_os = "windows"))]
    { let _ = (subfolder, label); Err(("501 Not Implemented", "viewport_snapshot_requires_windows".into())) }
    #[cfg(target_os = "windows")]
    {
        execute_windows(subfolder, label)
    }
}

#[cfg(target_os = "windows")]
fn execute_windows(subfolder: &str, label: &str) -> Result<String, (&'static str, String)> {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    let fail = |message: String| ("500 Internal Server Error", message);
    let app = AGENT_APP_HANDLE.get().ok_or_else(|| fail("application_unavailable".into()))?;
    let window = app.get_webview_window("main").ok_or_else(|| fail("main_webview_unavailable".into()))?;
    let flight = Arc::new(Flight { state: AtomicU8::new(QUEUED), deadline: Instant::now() + WAIT });
    {
        let mut current = active().lock().unwrap_or_else(|p| p.into_inner());
        if current.is_some() { return Err(("409 Conflict", "viewport_snapshot_busy".into())); }
        *current = Some(flight.clone());
    }
    // Install once for the single main WebView. A never-completing COM call remains
    // single-flight until its callback or destruction; timeout does not authorize a retry.
    static WATCHING: OnceLock<()> = OnceLock::new();
    WATCHING.get_or_init(|| window.on_window_event(|event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            if let Some(flight) = active().lock().unwrap_or_else(|p| p.into_inner()).take() { flight.cancel(); }
        }
    }));
    let path = match build_snapshot_artifact_path(Some(subfolder), Some(label), "png", "snapshot") {
        Ok(path) => path,
        Err(error) => { flight.cancel(); release(&flight); return Err(fail(error)); }
    };
    let (send, receive) = std::sync::mpsc::sync_channel::<Result<String, String>>(1);
    let callback_flight = flight.clone();
    let dispatched = window.with_webview(move |platform| {
        let outcome = (|| -> Result<(), String> {
            let controller = platform.controller();
            let mut bounds = Default::default();
            unsafe { controller.Bounds(&mut bounds) }.map_err(|_| "viewport_bounds_failed")?;
            let width = i64::from(bounds.right) - i64::from(bounds.left);
            let height = i64::from(bounds.bottom) - i64::from(bounds.top);
            if width <= 0 || height <= 0 || width as u64 * height as u64 > MAX_PIXELS {
                return Err("viewport_pixel_limit".into());
            }
            let webview = unsafe { controller.CoreWebView2() }.map_err(|_| "viewport_webview_failed")?;
            if !callback_flight.admit() { return Err("viewport_expired_before_admission".into()); }
            let done = callback_flight.clone();
            let completion_send = send.clone();
            let completion = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, json| {
                deliver(&done, &completion_send, status.map(|()| json).map_err(|_| "viewport_cdp_failed".to_owned()));
                Ok(())
            }));
            unsafe { webview.CallDevToolsProtocolMethod(
                windows_core::w!("Page.captureScreenshot"),
                windows_core::w!("{\"format\":\"png\",\"captureBeyondViewport\":false,\"fromSurface\":true}"),
                &completion,
            ) }.map_err(|_| "viewport_cdp_dispatch_failed".to_owned())
        })();
        if let Err(error) = outcome { callback_flight.cancel(); release(&callback_flight); let _ = send.try_send(Err(error)); }
    });
    if dispatched.is_err() { flight.cancel(); release(&flight); return Err(fail("viewport_ui_dispatch_failed".into())); }
    let received = receive.recv_timeout(flight.deadline.saturating_duration_since(Instant::now()));
    match received {
        Ok(response) => {
            let result = response.and_then(|response| decode_png(&response)).and_then(|bytes| {
                publish(&path, &bytes, &flight)?;
                Ok(path.to_string_lossy().into_owned())
            });
            flight.cancel(); release(&flight);
            result.map_err(fail)
        }
        Err(_) => {
            let previous = flight.state.swap(CANCELLED, Ordering::AcqRel);
            if previous != ADMITTED { release(&flight); }
            Err(("504 Gateway Timeout", if previous == ADMITTED {
                "viewport_snapshot_timeout_after_admission_no_publish_or_resend"
            } else { "viewport_snapshot_timeout_before_publication" }.into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flight(state: u8, future: bool) -> Flight {
        Flight { state: AtomicU8::new(state), deadline: if future { Instant::now()+WAIT } else { Instant::now()-WAIT } }
    }
    fn encoded(bytes: &[u8]) -> String { serde_json::json!({"data":base64::engine::general_purpose::STANDARD.encode(bytes)}).to_string() }
    fn png() -> Vec<u8> {
        let mut result=Vec::new();
        { let mut encoder=png::Encoder::new(&mut result,1,1);encoder.set_color(png::ColorType::Rgba);encoder.set_depth(png::BitDepth::Eight);encoder.write_header().unwrap().write_image_data(&[1,2,3,255]).unwrap(); }
        result
    }
    #[test]
    fn viewport_png_validation_rejects_malformed_and_oversized_data() {
        for component in ["", "WP-0340", "normal_options", "画像"] { assert!(validate_component(component).is_ok()); }
        for component in [".", "..", "../escape", "a/b", "a\\b", "a:b", " ", "a b", "tail.", "tail ", "NUL", "con.txt", "COM1", "LPT9.log", "COM¹", "a\n"] {
            assert!(validate_component(component).is_err(), "{component:?}");
        }
        assert!(decode_png("{}").is_err());assert!(decode_png("{\"error\":{}}").is_err());
        assert!(decode_png("{\"data\":\"!\"}").is_err());assert!(decode_png(&encoded(b"notpng")).is_err());
        assert!(decode_png(&"x".repeat(MAX_BYTES.div_ceil(3)*4+1025)).is_err());
        let valid=png();assert_eq!(decode_png(&encoded(&valid)).unwrap(),valid);
        let mut huge=valid;huge[16..20].copy_from_slice(&u32::MAX.to_be_bytes());assert!(decode_png(&encoded(&huge)).is_err());
    }
    #[test]
    fn viewport_deadline_cancel_and_double_completion_refuse_publication() {
        let expired=flight(QUEUED,false);assert!(!expired.admit());
        let current=flight(QUEUED,true);assert!(current.admit());assert!(!current.admit());assert!(current.complete());assert!(!current.complete());
        current.cancel();assert!(!current.publishable());
        let late=flight(ADMITTED,false);assert!(!late.complete());assert!(!late.publishable());
    }
    #[test]
    fn viewport_publication_is_exclusive_and_expiry_leaves_no_artifact() {
        let directory=tempfile::tempdir().unwrap();let path=directory.path().join("capture.png");let bytes=png();
        assert!(publish(&path,&bytes,&flight(READY,false)).is_err());assert!(!path.exists());
        publish(&path,&bytes,&flight(READY,true)).unwrap();assert_eq!(std::fs::read(&path).unwrap(),bytes);
        assert!(publish(&path,b"replacement",&flight(READY,true)).is_err());assert_eq!(std::fs::read(&path).unwrap(),bytes);
        assert_eq!(directory.path().read_dir().unwrap().count(),1);
        let existing_temp=directory.path().join("existing.pending");std::fs::write(&existing_temp,b"prior-owner").unwrap();
        assert!(publish_to_temp(&directory.path().join("other.png"),&existing_temp,&bytes,&flight(READY,true)).is_err());
        assert_eq!(std::fs::read(&existing_temp).unwrap(),b"prior-owner");
        assert!(!directory.path().join("other.png").exists());
    }
    #[test]
    fn viewport_dispatch_failure_and_callback_ownership_are_request_local() {
        let old=Arc::new(flight(ADMITTED,true));let next=Arc::new(flight(QUEUED,true));
        *active().lock().unwrap()=Some(old.clone());
        // Dispatch failure cleans only its own slot, never a newer request.
        old.cancel();release(&old);assert!(active().lock().unwrap().is_none());
        *active().lock().unwrap()=Some(next.clone());release(&old);
        assert!(Arc::ptr_eq(active().lock().unwrap().as_ref().unwrap(),&next));
        assert!(next.admit());let(send,receive)=std::sync::mpsc::sync_channel(1);
        deliver(&next,&send,Err("native_failure".into()));
        assert_eq!(receive.try_recv().unwrap(),Err("native_failure".into()));
        deliver(&next,&send,Ok("duplicate".into()));assert!(receive.try_recv().is_err());
        assert!(Arc::ptr_eq(active().lock().unwrap().as_ref().unwrap(),&next));
        // A late completion after an admitted timeout cannot reach publication.
        let late=Arc::new(flight(ADMITTED,false));*active().lock().unwrap()=Some(late.clone());
        deliver(&late,&send,Ok("late".into()));assert!(receive.try_recv().is_err());
        assert!(!late.publishable());assert!(active().lock().unwrap().is_none());
    }
}
