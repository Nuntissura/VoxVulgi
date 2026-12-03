//! Cold-tile bench (WP-0357 MT-01, gate for MT-03): 30 cold tiles from the fixture JPEGs with 2
//! view workers and the real ffmpeg, at most 3,000 ms to the 30th tile.
//!
//! `VV_TILE_BENCH_DIR` = a folder of fixture JPEGs (read only), `VV_TILE_BENCH_FFMPEG` = ffmpeg.
//! Run: `cargo test --offline -j 4 --test bench -- --ignored --nocapture`.

use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

use voxvulgi_tiles::{fnv1a32_hex, FfmpegGenerator, Priority, Resolution, TileCache, TileConfig, TileKey, TileOutcome, TileSource};

#[test]
#[ignore = "needs VV_TILE_BENCH_DIR and VV_TILE_BENCH_FFMPEG"]
fn bench_cold_30_fixture_tiles() {
    let dir = PathBuf::from(std::env::var("VV_TILE_BENCH_DIR").expect("VV_TILE_BENCH_DIR"));
    let ffmpeg = PathBuf::from(std::env::var("VV_TILE_BENCH_FFMPEG").expect("VV_TILE_BENCH_FFMPEG"));
    let mut pictures: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg")))
        .collect();
    pictures.sort();
    pictures.truncate(30);
    assert_eq!(pictures.len(), 30, "need 30 fixture JPEGs in {}", dir.display());

    let root = std::env::temp_dir().join(format!("vv_tile_bench_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = Arc::clone(&events);
    let cache = TileCache::new(
        TileConfig::new(root.clone(), ffmpeg.clone()),
        Arc::new(FfmpegGenerator::new(ffmpeg)),
        Arc::new(|_: &std::path::Path| Some(u64::MAX)),
        Arc::new(move |event| recorded.lock().unwrap().push(event)),
    );
    let (sender, receiver) = mpsc::channel();
    let started = Instant::now();
    for (n, path) in pictures.iter().enumerate() {
        let media_path = path.to_string_lossy().into_owned();
        let version = fnv1a32_hex(&media_path);
        let key = TileKey::parse(&format!("bench{n:02}"), "t480", &version).unwrap();
        let source = TileSource::Media { path: path.clone(), seek_seconds: 0.0, still_jpeg: true };
        let sender = sender.clone();
        cache.request(key, Priority::View, Box::new(move || Resolution::Source(source, version)), Box::new(move |outcome| {
            let _ = sender.send((n, outcome, started.elapsed()));
        }));
    }
    let mut times = Vec::new();
    for _ in 0..30 {
        let (n, outcome, elapsed) = receiver.recv_timeout(Duration::from_secs(120)).unwrap();
        match outcome {
            TileOutcome::Ready { bytes, .. } => assert!(bytes.starts_with(&[0xFF, 0xD8]), "tile {n} is a JPEG"),
            other => panic!("tile {n}: {other:?}"),
        }
        times.push(elapsed);
    }
    let thirtieth = times.iter().max().unwrap().as_millis();
    let methods: Vec<String> = events.lock().unwrap().iter().filter_map(|event| match event {
        voxvulgi_tiles::TileEvent::Ready { source, .. } => Some(source.as_str().to_owned()),
        _ => None,
    }).collect();
    let lowres = methods.iter().filter(|method| *method == "ffmpeg_lowres").count();
    let files: usize = std::fs::read_dir(&root).map_or(0, |dirs| dirs.flatten().map(|sub| std::fs::read_dir(sub.path()).map_or(0, |f| f.count())).sum());
    println!("bench_cold_30_fixture_tiles: 30th tile ready at {thirtieth} ms; methods: {lowres} ffmpeg_lowres, {} ffmpeg; tile files written: {files}", methods.len() - lowres);
    println!("per tile ms (completion order): {:?}", times.iter().map(Duration::as_millis).collect::<Vec<_>>());
    cache.shutdown(Duration::from_secs(2));
    let _ = std::fs::remove_dir_all(&root);
    assert!(thirtieth <= 3_000, "30th cold tile at {thirtieth} ms, gate 3,000 ms");
}
