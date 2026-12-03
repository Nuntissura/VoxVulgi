//! Tile generation behind a trait; `FfmpegGenerator` is the shipped implementation and tests
//! inject fakes (VV-0357-TD-011, TD-012, TD-019).

use std::{
    borrow::Cow,
    ffi::OsString,
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{jpeg_width, lowres_factor, Tier, TileSource};

/// Windows process creation flag: no console window for the child (as engine `cmd.rs`).
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const STDERR_KEEP_BYTES: usize = 2_048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileMethod {
    Copied,
    Ffmpeg,
    FfmpegLowres,
}

impl TileMethod {
    /// The `source` field of the `sourcebook_tile_ready` trace row.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copied => "copied",
            Self::Ffmpeg => "ffmpeg",
            Self::FfmpegLowres => "ffmpeg_lowres",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Generated {
    pub bytes: Vec<u8>,
    pub method: TileMethod,
}

pub trait TileGenerator: Send + Sync {
    fn generate(&self, source: &TileSource, timeout: Duration) -> Result<Generated, String>;

    /// Stops running work at shutdown (kills ffmpeg children); later calls fail at once.
    fn cancel_all(&self) {}
}

pub struct FfmpegGenerator {
    ffmpeg: PathBuf,
    tier: Tier,
    canceled: Arc<AtomicBool>,
}

impl FfmpegGenerator {
    pub fn new(ffmpeg: PathBuf) -> Self {
        Self { ffmpeg, tier: Tier::T480, canceled: Arc::new(AtomicBool::new(false)) }
    }

    fn run(&self, args: Vec<OsString>, deadline: Instant) -> Result<Vec<u8>, String> {
        if self.canceled.load(Ordering::Acquire) {
            return Err("tile cache is shutting down".into());
        }
        let mut command = Command::new(&self.ffmpeg);
        command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        background(&mut command);
        let mut child = command.spawn().map_err(|error| format!("ffmpeg did not start: {error}"))?;
        let stdout = child.stdout.take().ok_or("ffmpeg stdout unavailable")?;
        let stderr = child.stderr.take().ok_or("ffmpeg stderr unavailable")?;
        let (sender, receiver) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = BufReader::new(stdout).read_to_end(&mut bytes).map(|_| bytes);
            let _ = sender.send(());
            result
        });
        let errors = thread::spawn(move || {
            let mut text = Vec::new();
            let _ = BufReader::new(stderr).read_to_end(&mut text);
            let start = text.len().saturating_sub(STDERR_KEEP_BYTES);
            String::from_utf8_lossy(&text[start..]).trim().to_owned()
        });
        // Wait for the output to end, then for the process, within the deadline.
        let stopped = loop {
            if self.canceled.load(Ordering::Acquire) {
                break Some("ffmpeg stopped: tile cache is shutting down");
            }
            let now = Instant::now();
            if now >= deadline {
                break Some("ffmpeg timed out");
            }
            match receiver.recv_timeout((deadline - now).min(Duration::from_millis(25))) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        let status = match stopped {
            Some(reason) => {
                kill(&mut child);
                let _ = reader.join();
                let _ = errors.join();
                return Err(reason.into());
            }
            None => wait_until(&mut child, deadline, &self.canceled),
        };
        let output = reader.join().map_err(|_| "ffmpeg output reader failed".to_string())?;
        let stderr = errors.join().unwrap_or_default();
        let status = status?;
        if !status.success() {
            return Err(format!("ffmpeg exited with {status}: {stderr}"));
        }
        let bytes = output.map_err(|error| format!("ffmpeg output unreadable: {error}"))?;
        if !bytes.starts_with(&[0xFF, 0xD8]) {
            return Err("ffmpeg produced no JPEG".into());
        }
        Ok(bytes)
    }
}

impl TileGenerator for FfmpegGenerator {
    fn generate(&self, source: &TileSource, timeout: Duration) -> Result<Generated, String> {
        let deadline = Instant::now() + timeout;
        match source {
            TileSource::Copy(path) => {
                let bytes = std::fs::read(path).map_err(|error| format!("thumbnail unreadable: {error}"))?;
                if !bytes.starts_with(&[0xFF, 0xD8]) {
                    return Err("thumbnail is not a JPEG".into());
                }
                Ok(Generated { bytes, method: TileMethod::Copied })
            }
            TileSource::Media { path, seek_seconds, still_jpeg } => {
                let max_width = self.tier.max_width();
                let lowres = if *still_jpeg {
                    File::open(path).ok().and_then(|file| jpeg_width(BufReader::new(file)))
                        .map_or(0, |width| lowres_factor(width, max_width))
                } else {
                    0
                };
                if lowres > 0 {
                    if let Ok(bytes) = self.run(ffmpeg_args(path, *seek_seconds, lowres, max_width), deadline) {
                        return Ok(Generated { bytes, method: TileMethod::FfmpegLowres });
                    }
                }
                let bytes = self.run(ffmpeg_args(path, *seek_seconds, 0, max_width), deadline)?;
                Ok(Generated { bytes, method: TileMethod::Ffmpeg })
            }
        }
    }

    fn cancel_all(&self) {
        self.canceled.store(true, Ordering::Release);
    }
}

/// The ffmpeg arguments of one tile: one frame, at most `max_width` wide, JPEG quality 3, to
/// stdout. Input options: no stdin, local files only, and `-lowres` only when asked for.
pub fn ffmpeg_args(input: &Path, seek_seconds: f64, lowres: u8, max_width: u32) -> Vec<OsString> {
    let seek = if seek_seconds.is_finite() && seek_seconds > 0.0 { seek_seconds } else { 0.0 };
    let mut args: Vec<OsString> = ["-nostdin", "-y", "-hide_banner", "-loglevel", "error", "-protocol_whitelist", "file"]
        .into_iter().map(OsString::from).collect();
    if lowres > 0 {
        args.extend(["-lowres".into(), lowres.to_string().into()]);
    }
    // No `-ss` at 0: ffmpeg 8.1.1 drops the only frame of a still JPEG after `-ss 0.000`
    // ("Output file is empty"; measured on the WP-0356 fixtures, 2026-12-03).
    if seek > 0.0 {
        args.extend(["-ss".into(), format!("{seek:.3}").into()]);
    }
    args.extend(["-i".into(), ffmpeg_input_path(input).as_os_str().to_owned()]);
    args.extend(
        ["-frames:v", "1", "-vf", &format!("scale='min({max_width},iw)':-2"), "-q:v", "3", "-f", "mjpeg", "pipe:1"]
            .into_iter().map(OsString::from),
    );
    args
}

/// Paths below `MAX_PATH` (260 UTF-16 units including the terminating NUL) need no `\\?\`.
const LEGACY_PATH_LIMIT: usize = 259;

/// The path ffmpeg gets for `-i`: `\\?\D:\x` as `D:\x` and `\\?\UNC\server\share\x` as
/// `\\server\share\x` when that plain form names the same file within the legacy length limit;
/// otherwise the path unchanged. The `?` of a verbatim path makes ffmpeg's image2 demuxer treat
/// the name as a glob pattern and take the codec from the extension, so a WebP named `.jpg`
/// goes to the MJPEG decoder (D-6); with the plain path ffmpeg probes the content.
pub fn ffmpeg_input_path(path: &Path) -> Cow<'_, Path> {
    let Some(text) = path.to_str() else { return Cow::Borrowed(path) };
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        let mut parts = rest.splitn(3, '\\');
        let (server, share) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if server.is_empty() || share.is_empty() || !plain_components(rest) {
            return Cow::Borrowed(path);
        }
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        let drive = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
        if !drive || !plain_components(&rest[3..]) {
            return Cow::Borrowed(path);
        }
        rest.to_owned()
    } else {
        return Cow::Borrowed(path);
    };
    if plain.encode_utf16().count() > LEGACY_PATH_LIMIT {
        return Cow::Borrowed(path);
    }
    Cow::Owned(PathBuf::from(plain))
}

/// True when Win32 path normalization leaves every component as it is: no empty, `.` or `..`
/// component, no `/`, no trailing dot or space, and no reserved device name.
fn plain_components(rest: &str) -> bool {
    const DEVICES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    !rest.contains('/')
        && rest.split('\\').all(|part| {
            let stem = part.split('.').next().unwrap_or(part).trim_end_matches(' ').to_ascii_uppercase();
            let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit();
            !part.is_empty() && !part.ends_with('.') && !part.ends_with(' ')
                && !DEVICES.contains(&stem.as_str()) && !numbered
        })
}

#[cfg(windows)]
fn background(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn background(_command: &mut Command) {}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_until(child: &mut Child, deadline: Instant, canceled: &AtomicBool) -> Result<std::process::ExitStatus, String> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => {
                kill(child);
                return Err(format!("ffmpeg wait failed: {error}"));
            }
        }
        if canceled.load(Ordering::Acquire) || Instant::now() >= deadline {
            kill(child);
            return Err("ffmpeg did not exit in time".into());
        }
        thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(args: &[OsString]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn arguments_match_todays_thumbnail_rules() {
        let args = text(&ffmpeg_args(Path::new("in put.mkv"), 2.5, 0, 480));
        let joined = args.join(" ");
        for required in [
            "-nostdin", "-y", "-protocol_whitelist file", "-ss 2.500", "-i in put.mkv", "-frames:v 1",
            "-vf scale='min(480,iw)':-2", "-q:v 3", "-f mjpeg pipe:1",
        ] {
            assert!(joined.contains(required), "missing {required} in {joined}");
        }
        assert!(!args.iter().any(|arg| arg == "-lowres"));
        // Input options come before the input.
        let input = args.iter().position(|arg| arg == "-i").unwrap();
        for option in ["-nostdin", "-protocol_whitelist", "-ss"] {
            assert!(args.iter().position(|arg| arg == option).unwrap() < input, "{option}");
        }
    }

    #[test]
    fn lowres_only_when_asked_and_before_the_input() {
        let args = text(&ffmpeg_args(Path::new("big.jpg"), 0.0, 3, 480));
        let lowres = args.iter().position(|arg| arg == "-lowres").unwrap();
        assert_eq!(args[lowres + 1], "3");
        assert!(lowres < args.iter().position(|arg| arg == "-i").unwrap());
        // A still picture (seek 0) gets no `-ss`, which would drop its only frame.
        assert!(!args.iter().any(|arg| arg == "-ss"));
        assert!(!text(&ffmpeg_args(Path::new("x"), f64::NAN, 0, 480)).iter().any(|arg| arg == "-ss"));
    }

    fn input(path: &str) -> String {
        ffmpeg_input_path(Path::new(path)).to_string_lossy().into_owned()
    }

    #[test]
    fn ffmpeg_gets_plain_paths_for_verbatim_ones() {
        // D-6: the `?` of `\\?\` made ffmpeg glob-match the name and decode a WebP `.jpg` as MJPEG.
        assert_eq!(input(r"\\?\D:\vv\media\a.jpg"), r"D:\vv\media\a.jpg");
        assert_eq!(input(r"\\?\c:\Users\x y\b.webp"), r"c:\Users\x y\b.webp");
        assert_eq!(input(r"\\?\UNC\nas\share\photos\c.jpg"), r"\\nas\share\photos\c.jpg");
        // Already plain paths and relative names are passed unchanged.
        for unchanged in [r"D:\vv\a.jpg", r"\\nas\share\a.jpg", "in put.mkv"] {
            assert_eq!(input(unchanged), unchanged);
        }
        // The arguments carry the plain path.
        let args = text(&ffmpeg_args(Path::new(r"\\?\D:\vv\a.jpg"), 0.0, 0, 480));
        let at = args.iter().position(|arg| arg == "-i").unwrap();
        assert_eq!(args[at + 1], r"D:\vv\a.jpg");
        assert!(!args.iter().any(|arg| arg.contains(r"\\?\")));
    }

    #[test]
    fn verbatim_form_is_kept_when_it_is_needed() {
        // Long paths: the plain form must stay within 259 characters.
        let at_limit = format!(r"D:\{}", "a".repeat(256));
        assert_eq!(at_limit.len(), 259);
        assert_eq!(input(&format!(r"\\?\{at_limit}")), at_limit);
        let over = format!(r"D:\{}", "a".repeat(257));
        assert_eq!(input(&format!(r"\\?\{over}")), format!(r"\\?\{over}"));
        let unc_over = format!(r"\\?\UNC\nas\share\{}", "b".repeat(250));
        assert_eq!(input(&unc_over), unc_over);
        let unc_at_limit = format!(r"nas\share\{}", "b".repeat(259 - 12));
        assert_eq!(input(&format!(r"\\?\UNC\{unc_at_limit}")), format!(r"\\{unc_at_limit}"));
        // Names Win32 normalization would change, and verbatim forms without a plain equivalent.
        for kept in [
            r"\\?\D:\vv\trailing.\a.jpg", r"\\?\D:\vv\space \a.jpg", r"\\?\D:\vv\..\a.jpg", r"\\?\D:\vv\.\a.jpg",
            r"\\?\D:\vv\\a.jpg", r"\\?\D:\vv/a.jpg", r"\\?\D:\vv\CON", r"\\?\D:\vv\nul.txt", r"\\?\D:\vv\com1.jpg",
            r"\\?\D:\vv\Lpt9", r"\\?\D:", r"\\?\D:\", r"\\?\UNC\nas", r"\\?\UNC\nas\\x.jpg",
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\a.jpg", r"\\?\GLOBALROOT\Device\X\a.jpg",
        ] {
            assert_eq!(input(kept), kept);
        }
        // Device-like names that are ordinary files.
        assert_eq!(input(r"\\?\D:\vv\console.jpg"), r"D:\vv\console.jpg");
        assert_eq!(input(r"\\?\D:\vv\com10.jpg"), r"D:\vv\com10.jpg");
    }

    /// Engine `cmd.rs` uses the same flag for background tools; every tile ffmpeg carries it.
    #[test]
    fn ffmpeg_runs_without_a_console_window() {
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
        let source = include_str!("generate.rs");
        let run = &source[source.find("fn run(").unwrap()..source.find("impl TileGenerator for").unwrap()];
        assert!(run.contains("background(&mut command);"));
        assert!(source.contains("command.creation_flags(CREATE_NO_WINDOW);"));
        assert!(run.contains(".stdin(Stdio::null())"));
    }

    #[test]
    fn copy_source_reads_the_thumbnail_and_refuses_non_jpeg() {
        let dir = std::env::temp_dir().join(format!("vv_tiles_copy_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("good.jpg"), dir.join("bad.jpg"));
        std::fs::write(&good, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        std::fs::write(&bad, b"not a jpeg").unwrap();
        let generator = FfmpegGenerator::new(PathBuf::from("ffmpeg-not-used"));
        let copied = generator.generate(&TileSource::Copy(good), Duration::from_secs(1)).unwrap();
        assert_eq!(copied.method, TileMethod::Copied);
        assert!(generator.generate(&TileSource::Copy(bad), Duration::from_secs(1)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn canceled_generator_starts_nothing() {
        let generator = FfmpegGenerator::new(PathBuf::from("ffmpeg-not-used"));
        generator.cancel_all();
        let source = TileSource::Media { path: "x.mkv".into(), seek_seconds: 0.0, still_jpeg: false };
        assert!(generator.generate(&source, Duration::from_secs(1)).unwrap_err().contains("shutting down"));
    }
}
