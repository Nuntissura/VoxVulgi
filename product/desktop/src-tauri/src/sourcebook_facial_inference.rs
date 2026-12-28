//! WP-0390 A01 packaged inference proof on an isolated Sourcebook original.

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use facial_kit::{
    embedding::{cosine_checked, Embedding, DIMENSION},
    recognition::{
        rank_trusted, suggest, Competition, ScoredExemplar, Suggestion, SuggestionPolicy,
    },
};
use facial_kit_inference::{
    FaceObservation, FaceOutcome, FaceRejection, InferenceEngine, InferenceMode,
    AURAFACE_PROFILE_ID, AURAFACE_V1_SHA256, CPU_RUNTIME_ID, DETECTOR_PROFILE_ID,
    EMBEDDER_PROFILE_ID,
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::Manager;
use voxvulgi_engine::{
    paths::AppPaths,
    surreal_desktop_localization::{localization_media_input, localization_profile_file},
    surreal_trial::SurrealTrial,
};
use voxvulgi_sourcebook_host::{read_store_rows, ErrorCode, Host, ProfileKind, SbError};

pub(super) const COMMAND: &str = "sourcebook.facial.proof";
const CONFIG: &str = "wp0390_facial_proof.json";
const DETECTOR: &str = "wp0390_facial_detector.onnx";
const EMBEDDER: &str = "wp0390_facial_embedder.onnx";
const RASTER_PROFILE: &str = "encoded-source-raster-rgb-v1";
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CONFIG_BYTES: u64 = 4096;
const MAX_DETECTOR_BYTES: u64 = 4 * 1024 * 1024;
const MAX_EMBEDDER_BYTES: u64 = 256 * 1024 * 1024;
const MAX_AXIS: u32 = 4096;
const MAX_PIXELS: u64 = 12_000_000;
static PROBE: Mutex<()> = Mutex::new(());
const REVIEW_CONFIG: &str = "sourcebook_facial_models.json";
const REVIEW_DETECTOR: &str = "sourcebook_facial_detector.onnx";
const REVIEW_EMBEDDER: &str = "sourcebook_facial_embedder.onnx";
const REVIEW_RASTER_PROFILE: &str = "upright-source-raster-rgb-v1";

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    DetectorOnly,
    Embedder,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::DetectorOnly => "detector_only",
            Self::Embedder => "embedder",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    item_id: String,
    fetch_id: String,
    expected_item_rev: u64,
    expected_sha256: String,
    mode: Mode,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    detector_sha256: String,
    detector_profile: String,
    cpu_runtime: String,
    embedder_sha256: Option<String>,
    embedder_profile: Option<String>,
    #[serde(default)]
    review_policy: Option<ReviewPolicy>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReviewPolicy {
    pub minimum_quality: f32,
    pub minimum_similarity: f32,
    pub minimum_margin: f32,
    pub minimum_independent_exemplars: usize,
}

impl ReviewPolicy {
    fn valid(self) -> bool {
        (0.0..=1.0).contains(&self.minimum_quality)
            && (0.0..=1.0).contains(&self.minimum_similarity)
            && (0.0..=1.0).contains(&self.minimum_margin)
            && (2..=16).contains(&self.minimum_independent_exemplars)
    }
}
#[derive(Deserialize, PartialEq, Eq)]
struct ItemRecord {
    hash: String,
    rev: u64,
}

#[derive(Deserialize, PartialEq, Eq)]
struct FetchedRecord {
    scrape_id: String,
    store_path: String,
    size: u64,
    rev: u64,
}

#[derive(PartialEq, Eq)]
struct Original {
    item: ItemRecord,
    fetched: FetchedRecord,
    media_path: String,
    home: PathBuf,
}

pub(super) struct ReviewModels {
    pub generation: String,
    pub policy_revision: String,
    pub policy: Option<ReviewPolicy>,
    pub engine: InferenceEngine,
}

pub(super) struct ReviewProfile {
    pub generation: String,
    pub policy_revision: String,
}

pub(super) struct ReviewImage {
    pub original: File,
    pub raster: RgbImage,
    pub content_revision: String,
    pub item_revision: u64,
}

fn registered_item(host: &Host, item_id: &str) -> Result<ItemRecord, SbError> {
    let row = voxvulgi_sourcebook_host::face_review::source_row(host.port(), item_id)
        .map_err(|error| match error.code {
            ErrorCode::NotFound => stale_original(),
            _ => redact_store_error(error),
        })?;
    Ok(ItemRecord { hash: row.source.content, rev: row.item_revision })
}

fn review_request(host: &Host, item_id: &str, item_revision: u64) -> Result<Request, SbError> {
    if !valid_item_id(item_id) {
        return Err(SbError::invalid_input(
            "Choose an existing Sourcebook image.",
        ));
    }
    let item = registered_item(host, item_id)?;
    if item.rev != item_revision || !is_sha256(&item.hash) {
        return Err(stale_original());
    }
    let captures: Vec<String> = read_store_rows(
        host.port(),
        "SELECT VALUE fetch_id FROM sb_fetched WHERE scrape_id = $hash AND state = 'registered'
         AND how = 'stored' AND <string>item_id = <string>$item LIMIT 1;",
        json!({"item": item_id, "hash": item.hash}),
    )
    .map_err(redact_store_error)?;
    Ok(Request {
        item_id: item_id.into(),
        fetch_id: captures.into_iter().next().ok_or_else(stale_original)?,
        expected_item_rev: item_revision,
        expected_sha256: item.hash,
        mode: Mode::DetectorOnly,
    })
}

pub(super) fn review_image(
    host: &Host,
    item_id: &str,
    item_revision: u64,
) -> Result<ReviewImage, SbError> {
    let trial = review_store()?;
    review_image_in_store(host, &trial, item_id, item_revision)
}

pub(super) fn review_image_in_store(
    host: &Host,
    trial: &SurrealTrial,
    item_id: &str,
    item_revision: u64,
) -> Result<ReviewImage, SbError> {
    let request = review_request(host, item_id, item_revision)?;
    let original = read_original(host, trial, &request)?;
    let path = review_original_path(host, &original)?;
    let mut file = open_bounded_file(&path, &path, MAX_IMAGE_BYTES).map_err(|_| stale_original())?;
    let bytes = read_open_file(&mut file, MAX_IMAGE_BYTES).map_err(|_| stale_original())?;
    if bytes.len() as u64 != original.fetched.size
        || sha256(&bytes) != request.expected_sha256
        || original != read_original(host, trial, &request)?
        || review_original_path(host, &original)? != path
    {
        return Err(stale_original());
    }
    Ok(ReviewImage {
        original: file,
        raster: decode_raster(&bytes, true)?,
        content_revision: request.expected_sha256,
        item_revision,
    })
}

pub(super) fn verify_review_original(
    host: &Host,
    item_id: &str,
    item_revision: u64,
) -> Result<(), SbError> {
    let trial = review_store()?;
    verify_review_original_in_store(host, &trial, item_id, item_revision).map(drop)
}

pub(super) fn verify_review_original_in_store(
    host: &Host,
    trial: &SurrealTrial,
    item_id: &str,
    item_revision: u64,
) -> Result<File, SbError> {
    let request = review_request(host, item_id, item_revision)?;
    let original = read_original(host, trial, &request)?;
    let path = review_original_path(host, &original)?;
    let mut file =
        open_bounded_file(&path, &path, original.fetched.size).map_err(|_| stale_original())?;
    let mut digest = Sha256::new();
    let copied = std::io::copy(
        &mut (&mut file).take(original.fetched.size.saturating_add(1)),
        &mut digest,
    )
    .map_err(|_| stale_original())?;
    if copied != original.fetched.size
        || hex::encode(digest.finalize()) != request.expected_sha256
        || original != read_original(host, trial, &request)?
        || path != review_original_path(host, &original)?
    {
        return Err(stale_original());
    }
    Ok(file)
}

pub(super) fn review_store() -> Result<Arc<SurrealTrial>, SbError> {
    crate::AGENT_APP_HANDLE
        .get()
        .and_then(|app| app.try_state::<Arc<SurrealTrial>>())
        .map(|state| Arc::clone(state.inner()))
        .ok_or_else(|| not_ready("Wait for the library store to become available."))
}

fn review_original_path(host: &Host, original: &Original) -> Result<PathBuf, SbError> {
    let paths = host.frame_paths();
    let (root, _, isolated) = host.sorter_paths();
    let root = root.canonicalize().map_err(|_| stale_original())?;
    let resolve = |value: &str| {
        localization_media_input(paths, value)
            .and_then(|path| path.canonicalize().map_err(|error| error.to_string()))
            .map_err(|_| stale_original())
    };
    let media = resolve(&original.media_path)?;
    let home = resolve(original.home.to_str().ok_or_else(stale_original)?)?;
    if media != home || !home.starts_with(&root) || home == root {
        return Err(stale_original());
    }
    if isolated
        && !root.starts_with(
            paths
                .base_dir
                .canonicalize()
                .map_err(|_| stale_original())?,
        )
    {
        return Err(stale_original());
    }
    Ok(home)
}

fn valid_item_id(item_id: &str) -> bool {
    !item_id.is_empty()
        && item_id.len() <= 128
        && item_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn review_configuration(paths: &AppPaths) -> Result<(Config, ReviewProfile), SbError> {
    let bytes = read_config_file(paths, REVIEW_CONFIG, MAX_CONFIG_BYTES)?;
    let config: Config = serde_json::from_slice(&bytes)
        .map_err(|_| not_ready("The Sourcebook Facial model manifest is malformed."))?;
    let embedder_hash = match (
        config.embedder_sha256.as_deref(),
        config.embedder_profile.as_deref(),
    ) {
        (None, None) => None,
        (Some(hash), Some(profile)) if is_sha256(hash) && profile == EMBEDDER_PROFILE_ID => {
            Some(hash)
        }
        (Some(AURAFACE_V1_SHA256), Some(AURAFACE_PROFILE_ID)) => Some(AURAFACE_V1_SHA256),
        _ => {
            return Err(not_ready(
                "The Sourcebook Facial embedder profile is invalid.",
            ))
        }
    };
    if !is_sha256(&config.detector_sha256)
        || config.detector_profile != DETECTOR_PROFILE_ID
        || config.cpu_runtime != CPU_RUNTIME_ID
        || config
            .review_policy
            .is_some_and(|policy| !policy.valid() || embedder_hash.is_none())
    {
        return Err(not_ready(
            "The Sourcebook Facial detector or CPU profile is invalid.",
        ));
    }

    let profile = ReviewProfile {
        generation: model_generation(&config, embedder_hash, REVIEW_RASTER_PROFILE),
        policy_revision: sha256(&bytes),
    };
    Ok((config, profile))
}

pub(super) fn review_profile(paths: &AppPaths) -> Result<ReviewProfile, SbError> {
    review_configuration(paths).map(|(_, profile)| profile)
}

/// Models come from the current host profile. Analysis never fetches weights.
pub(super) fn review_models(paths: &AppPaths) -> Result<ReviewModels, SbError> {
    let (config, profile) = review_configuration(paths)?;
    let detector = read_model(
        paths,
        REVIEW_DETECTOR,
        MAX_DETECTOR_BYTES,
        &config.detector_sha256,
    )?;
    let embedder = config
        .embedder_sha256
        .as_deref()
        .map(|hash| read_model(paths, REVIEW_EMBEDDER, MAX_EMBEDDER_BYTES, hash))
        .transpose()?;
    let mode = match (embedder.as_deref(), config.embedder_profile.as_deref()) {
        (Some(bytes), Some(AURAFACE_PROFILE_ID)) => InferenceMode::AuraFaceV1(bytes),
        (Some(bytes), _) => InferenceMode::Embedder(bytes),
        (None, _) => InferenceMode::DetectorOnly,
    };
    let engine = InferenceEngine::load(&detector, mode).map_err(|error| {
        not_ready(format!(
            "The Sourcebook Facial model was refused ({}).",
            error.code()
        ))
    })?;
    Ok(ReviewModels {
        generation: profile.generation,
        policy_revision: profile.policy_revision,
        policy: config.review_policy,
        engine,
    })
}

pub(super) fn enabled(profile: ProfileKind) -> bool {
    profile == ProfileKind::Headless
        && std::env::var("VOXVULGI_SOURCEBOOK_FACIAL_PROOF").as_deref() == Ok("1")
}

pub(super) fn run(host: &Host, input: &Value, actor_verified: bool) -> Result<Value, SbError> {
    if actor_verified || !enabled(host.profile()) {
        return Err(SbError::new(
            ErrorCode::NotPermitted,
            "Use the full bridge token on an opted-in agent-headless profile.",
        ));
    }
    let request: Request = serde_json::from_value(input.clone()).map_err(|_| {
        SbError::invalid_input(
            "Supply the item ID, fetch ID, expected item revision, SHA-256 and mode.",
        )
    })?;
    if !valid_item_id(&request.item_id)
        || !is_sha256(&request.fetch_id)
        || !is_sha256(&request.expected_sha256)
    {
        return Err(SbError::invalid_input(
            "Use a library item ID and lowercase SHA-256 values.",
        ));
    }

    let _guard = PROBE.try_lock().map_err(|_| {
        SbError::new(ErrorCode::Busy, "A Facial proof is already running.").with_retry_after(500)
    })?;
    let trial = crate::AGENT_APP_HANDLE
        .get()
        .and_then(|app| app.try_state::<std::sync::Arc<SurrealTrial>>())
        .ok_or_else(|| not_ready("Wait for the library store to become available."))?;
    let paths = host.frame_paths();
    let original = read_original(host, trial.inner(), &request)?;
    let bytes = read_original_file(paths, &original)?;
    if sha256(&bytes) != request.expected_sha256 || bytes.len() as u64 != original.fetched.size {
        return Err(stale_original());
    }
    let raster = decode_image(&bytes)?;
    let config_bytes = read_config_file(paths, CONFIG, MAX_CONFIG_BYTES)?;
    let config: Config = serde_json::from_slice(&config_bytes)
        .map_err(|_| not_ready("The Facial proof configuration is malformed."))?;
    let embedder_hash = config.embedder_sha256.as_deref();
    let valid_embedder = match (embedder_hash, config.embedder_profile.as_deref()) {
        (None, None) => request.mode == Mode::DetectorOnly,
        (Some(hash), Some(profile)) => is_sha256(hash) && profile == EMBEDDER_PROFILE_ID,
        _ => false,
    };
    if !is_sha256(&config.detector_sha256)
        || config.detector_profile != DETECTOR_PROFILE_ID
        || config.cpu_runtime != CPU_RUNTIME_ID
        || !valid_embedder
    {
        return Err(not_ready(
            "The Facial proof configuration does not match the requested model profiles.",
        ));
    }
    let detector = read_model(paths, DETECTOR, MAX_DETECTOR_BYTES, &config.detector_sha256)?;
    let embedder = if request.mode == Mode::Embedder {
        let hash =
            embedder_hash.ok_or_else(|| not_ready("The Facial proof embedder is unavailable."))?;
        Some(read_model(paths, EMBEDDER, MAX_EMBEDDER_BYTES, hash)?)
    } else {
        None
    };
    let generation = model_generation(
        &config,
        embedder_hash.filter(|_| embedder.is_some()),
        RASTER_PROFILE,
    );
    let mode = embedder
        .as_deref()
        .map_or(InferenceMode::DetectorOnly, InferenceMode::Embedder);
    let engine = InferenceEngine::load(&detector, mode);
    drop(detector);
    drop(embedder);
    let faces = engine
        .and_then(|engine| engine.analyze(&raster))
        .map_err(|error| {
            not_ready(format!(
                "Facial inference refused the proof model or input ({}).",
                error.code()
            ))
        })?;

    if original != read_original(host, trial.inner(), &request)? {
        return Err(stale_original());
    }
    verify_original_home(paths, &original)?;
    let observed_count = faces.len();
    let faces: Vec<Value> = faces
        .into_iter()
        .map(|face| face_receipt(face, &generation))
        .collect();
    Ok(json!({
        "status": "analyzed",
        "scope": "isolated_sourcebook_proof",
        "item_id": request.item_id,
        "item_rev": original.item.rev,
        "fetch_id": request.fetch_id,
        "fetch_rev": original.fetched.rev,
        "source_sha256": request.expected_sha256,
        "mode": request.mode.name(),
        "generation": generation,
        "source_raster": {"profile": RASTER_PROFILE, "width": raster.width(), "height": raster.height()},
        "detector": {"profile": DETECTOR_PROFILE_ID, "sha256": config.detector_sha256},
        "embedder": embedder_hash.filter(|_| request.mode == Mode::Embedder).map(|hash|
            json!({"profile": EMBEDDER_PROFILE_ID, "sha256": hash})),
        "runtime": CPU_RUNTIME_ID,
        "face_count": observed_count,
        "faces": faces,
        "writes": 0
    }))
}

fn model_generation(config: &Config, embedder_hash: Option<&str>, raster_profile: &str) -> String {
    sha256(
        [
            raster_profile,
            DETECTOR_PROFILE_ID,
            &config.detector_sha256,
            embedder_hash
                .and(config.embedder_profile.as_deref())
                .unwrap_or(""),
            embedder_hash.unwrap_or(""),
            CPU_RUNTIME_ID,
        ]
        .join("\n")
        .as_bytes(),
    )
}

fn read_original(
    host: &Host,
    trial: &SurrealTrial,
    request: &Request,
) -> Result<Original, SbError> {
    let params = json!({"item": request.item_id, "fetch": request.fetch_id});
    let item = registered_item(host, &request.item_id)?;
    if item.hash != request.expected_sha256 || item.rev != request.expected_item_rev {
        return Err(stale_original());
    }
    let rows: Vec<FetchedRecord> = read_store_rows(
        host.port(),
        "SELECT scrape_id, store_path, size, rev FROM type::record('sb_fetched', $fetch)
         WHERE state = 'registered' AND how = 'stored' AND <string>item_id = <string>$item;",
        params,
    )
    .map_err(redact_store_error)?;
    let fetched = rows.into_iter().next().ok_or_else(stale_original)?;
    if fetched.scrape_id != request.expected_sha256 {
        return Err(stale_original());
    }
    let relative_home = Path::new(&fetched.store_path);
    if relative_home.as_os_str().is_empty()
        || fetched.store_path.contains(':')
        || !relative_home
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(stale_original());
    }
    let library = trial
        .desktop_get_library_item(&request.item_id)
        .map_err(|_| not_ready("The canonical library item is unavailable."))?;
    if library.id != request.item_id || library.file_status != "available" {
        return Err(stale_original());
    }
    let home = host.sorter_paths().0.join(relative_home);
    Ok(Original {
        item,
        fetched,
        media_path: library.media_path,
        home,
    })
}

fn verify_original_home(paths: &AppPaths, original: &Original) -> Result<PathBuf, SbError> {
    let media =
        localization_profile_file(paths, &original.media_path).map_err(|_| stale_original())?;
    let home = original.home.to_str().ok_or_else(stale_original)?;
    let home = localization_profile_file(paths, home).map_err(|_| stale_original())?;
    if media != home {
        return Err(stale_original());
    }
    Ok(media)
}

fn read_original_file(paths: &AppPaths, original: &Original) -> Result<Vec<u8>, SbError> {
    let media = verify_original_home(paths, original)?;
    if original.fetched.size > MAX_IMAGE_BYTES {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            "The original exceeds the Facial proof file limit.",
        ));
    }
    read_bounded(paths, &media, MAX_IMAGE_BYTES).map_err(|_| stale_original())
}

fn read_config_file(paths: &AppPaths, name: &str, max_bytes: u64) -> Result<Vec<u8>, SbError> {
    read_bounded(paths, &paths.config_dir().join(name), max_bytes).map_err(|_| {
        not_ready(
            "A Facial proof configuration or model file is unavailable or outside its profile.",
        )
    })
}

fn read_model(
    paths: &AppPaths,
    name: &str,
    max_bytes: u64,
    hash: &str,
) -> Result<Vec<u8>, SbError> {
    let bytes = read_config_file(paths, name, max_bytes)?;
    if sha256(&bytes) != hash {
        return Err(not_ready(
            "A Facial proof model does not match its configured SHA-256.",
        ));
    }
    Ok(bytes)
}

fn read_bounded(paths: &AppPaths, requested: &Path, max_bytes: u64) -> Result<Vec<u8>, ()> {
    let path = requested.to_str().ok_or(())?;
    let root = paths.base_dir.canonicalize().map_err(|_| ())?;
    let scoped = localization_profile_file(paths, path).map_err(|_| ())?;
    let expected = scoped.canonicalize().map_err(|_| ())?;
    if !expected.starts_with(&root) || expected == root {
        return Err(());
    }

    let bytes = read_bounded_file(&scoped, &expected, max_bytes)?;
    if localization_profile_file(paths, path).map_err(|_| ())? != scoped {
        return Err(());
    }
    Ok(bytes)
}

fn read_bounded_file(scoped: &Path, expected: &Path, max_bytes: u64) -> Result<Vec<u8>, ()> {
    let mut file = open_bounded_file(scoped, expected, max_bytes)?;
    read_open_file(&mut file, max_bytes)
}

fn read_open_file(file: &mut File, max_bytes: u64) -> Result<Vec<u8>, ()> {
    let size = file.metadata().map_err(|_| ())?.len();
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 != size {
        return Err(());
    }
    Ok(bytes)
}

fn open_bounded_file(scoped: &Path, expected: &Path, max_bytes: u64) -> Result<File, ()> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };

        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    let file = options.open(scoped).map_err(|_| ())?;
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file()
        || metadata.len() > max_bytes
        || !opened_path_matches(&file, &metadata, expected)
    {
        return Err(());
    }
    Ok(file)
}

#[cfg(windows)]
fn opened_path_matches(file: &File, metadata: &fs::Metadata, expected: &Path) -> bool {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, fs::MetadataExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return false;
    }
    let mut name = vec![0_u16; 32_768];
    // The buffer has the stated length and the File owns the open handle.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle() as _,
            name.as_mut_ptr(),
            name.len() as u32,
            0,
        )
    } as usize;
    length > 0
        && length < name.len()
        && Path::new(&OsString::from_wide(&name[..length])) == expected
}

#[cfg(unix)]
fn opened_path_matches(_file: &File, metadata: &fs::Metadata, expected: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(expected).is_ok_and(|current| {
        current.is_file() && current.dev() == metadata.dev() && current.ino() == metadata.ino()
    })
}

fn decode_image(bytes: &[u8]) -> Result<RgbImage, SbError> {
    decode_raster(bytes, false)
}

fn decode_raster(bytes: &[u8], upright: bool) -> Result<RgbImage, SbError> {
    let malformed = || {
        SbError::invalid_input(
            "The Sourcebook original is not a readable JPEG, PNG or WebP raster.",
        )
    };
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| malformed())?;
    let format = reader
        .format()
        .filter(|format| {
            matches!(
                format,
                ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
            )
        })
        .ok_or_else(malformed)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_AXIS);
    limits.max_image_height = Some(MAX_AXIS);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits.clone());
    let (width, height) = reader.into_dimensions().map_err(|_| malformed())?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            "The original exceeds the Facial pixel limit.",
        ));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| malformed())?;
    let orientation = if upright {
        Some(decoder.orientation().map_err(|_| malformed())?)
    } else {
        None
    };
    let mut raster = DynamicImage::from_decoder(decoder).map_err(|_| malformed())?;
    if let Some(orientation) = orientation {
        raster.apply_orientation(orientation);
    }
    Ok(raster.into_rgb8())
}

fn face_receipt(face: FaceObservation, generation: &str) -> Value {
    let outcome = match face.outcome {
        FaceOutcome::DetectorOnly => json!({"status": "detector_only"}),
        FaceOutcome::Rejected(FaceRejection::Geometry(error)) => {
            json!({"status": "rejected", "reason": error.code()})
        }
        FaceOutcome::Rejected(FaceRejection::Embedding(_)) => {
            json!({"status": "rejected", "reason": "embedding_failed"})
        }
        FaceOutcome::Embedded(values) => one_person_proof(generation, &values),
    };
    json!({"index": face.detection_index, "bbox_xywh": face.face.bbox, "outcome": outcome})
}

fn one_person_proof(generation: &str, values: &[f32]) -> Value {
    // A same-vector control proves the host used the actual inferred embedding and the kit's
    // ranking. It is not a reference from another image or evidence of recognition accuracy.
    let embedding = Embedding {
        generation,
        dimension: DIMENSION,
        values,
    };
    let similarity = match cosine_checked(embedding, embedding) {
        Ok(similarity) => similarity,
        Err(error) => return json!({"status": "rejected", "reason": error.code()}),
    };
    let ranked = rank_trusted(
        [ScoredExemplar {
            person: "proof-person",
            look: "proof-look",
            face: "proof-self-control",
            similarity,
        }],
        &BTreeSet::new(),
    );
    let decision = suggest(
        ranked.as_ref(),
        Some(1.0),
        Competition::Incomplete,
        SuggestionPolicy {
            minimum_quality: 0.5,
            minimum_similarity: 0.8,
            minimum_margin: 0.05,
        },
    );
    let decision = match decision {
        Suggestion::Suggested => "suggested",
        Suggestion::Ambiguous => "ambiguous",
        Suggestion::Unknown => "unknown",
        Suggestion::QualityBlocked => "quality_blocked",
        Suggestion::CompetitionInsufficient => "competition_insufficient",
        Suggestion::Unavailable => "unavailable",
    };
    json!({
        "status": "embedded",
        "gallery": "synthetic_single_person_self_control",
        "distinct_people": 1,
        "ranked": ranked.is_some(),
        "decision": decision
    })
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn stale_original() -> SbError {
    SbError::new(
        ErrorCode::RevConflict,
        "Reload the registered Sourcebook original, hash and item revision.",
    )
}

fn not_ready(message: impl Into<String>) -> SbError {
    SbError::new(ErrorCode::NotReady, message)
}

fn redact_store_error(error: SbError) -> SbError {
    SbError::new(
        error.code,
        "The Sourcebook proof could not read canonical registration.",
    )
}
