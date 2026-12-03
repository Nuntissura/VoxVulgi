//! Behaviour of `TileCache` with fake generators (WP-0357 MT-01 crate tests).

mod support;

use std::{
    fs,
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant, SystemTime},
};

use support::*;
use voxvulgi_tiles::{NotFoundReason, Priority, Resolution, TileEvent, TileKey, TileKind, TileOutcome, TileSource};

fn ready_kind(outcome: TileOutcome) -> TileKind {
    match outcome {
        TileOutcome::Ready { bytes, kind } => {
            assert_eq!(bytes, JPEG);
            kind
        }
        other => panic!("expected a ready tile, got {other:?}"),
    }
}

#[test]
fn single_flight_runs_one_generation_for_two_requests() {
    let generator = FakeGenerator::closed();
    let h = harness("single_flight", generator.clone(), PLENTY, |_| {});
    let first = send(&h.cache, key("item1"), Priority::View, media());
    wait_for("the first job to start", || h.cache.status().in_progress == 1);
    let second = send(&h.cache, key("item1"), Priority::View, media());
    generator.open();
    assert_eq!(ready_kind(wait(&first)), TileKind::Generated);
    assert_eq!(ready_kind(wait(&second)), TileKind::Generated);
    assert_eq!(generator.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn written_tile_is_a_hit_in_the_layout_without_part_files() {
    let generator = FakeGenerator::new(Duration::ZERO);
    let h = harness("hit", generator.clone(), PLENTY, |_| {});
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item2"), Priority::View, media()))), TileKind::Generated);
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item2"), Priority::View, media()))), TileKind::Hit);
    assert_eq!(generator.calls.load(Ordering::SeqCst), 1);
    let expected = h.cache.root().join(key("item2").relative_path());
    assert_eq!(files_under(&h.cache.root()), vec![expected]);
    let ready: Vec<_> = h.events.lock().unwrap().iter().filter(|event| matches!(event, TileEvent::Ready { .. })).cloned().collect();
    assert_eq!(ready.len(), 1, "one ready row per cold tile, none for the hit");
    if let TileEvent::Ready { requested_at_ms, started_at_ms, ready_at_ms, written, bytes, .. } = &ready[0] {
        assert!(requested_at_ms <= started_at_ms && started_at_ms <= ready_at_ms);
        assert!(*written);
        assert_eq!(*bytes, JPEG.len() as u64);
    }
    let counters = h.cache.status().counters;
    assert_eq!((counters.hit, counters.generated), (1, 1));
}

#[test]
fn copy_source_is_reported_as_copied() {
    let h = harness("copied", FakeGenerator::new(Duration::ZERO), PLENTY, |_| {});
    let copy = Resolution::Source(TileSource::Copy("thumb.jpg".into()), "0000abcd".into());
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item3"), Priority::View, copy))), TileKind::Copied);
}

#[test]
fn moved_media_is_cached_under_its_current_version() {
    let h = harness("version", FakeGenerator::new(Duration::ZERO), PLENTY, |_| {});
    let moved = Resolution::Source(TileSource::Media { path: "y.mkv".into(), seek_seconds: 1.0, still_jpeg: false }, "11111111".into());
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item4"), Priority::View, moved))), TileKind::Generated);
    let current = TileKey::parse("item4", "t480", "11111111").unwrap();
    assert_eq!(files_under(&h.cache.root()), vec![h.cache.root().join(current.relative_path())]);
}

#[test]
fn unknown_items_and_missing_media_are_not_found() {
    let h = harness("not_found", FakeGenerator::new(Duration::ZERO), PLENTY, |_| {});
    for (resolution, reason) in [
        (Resolution::UnknownItem, NotFoundReason::UnknownItem),
        (Resolution::NoMedia, NotFoundReason::NoMedia),
        (Resolution::OutsideProfile, NotFoundReason::OutsideProfile),
    ] {
        assert_eq!(wait(&send(&h.cache, key("item5"), Priority::View, resolution)), TileOutcome::NotFound(reason));
    }
    assert!(matches!(wait(&send(&h.cache, key("item5"), Priority::View, Resolution::Failed("store".into()))), TileOutcome::Failed(_)));
    let counters = h.cache.status().counters;
    assert_eq!((counters.no_media, counters.failed), (3, 1));
}

#[test]
fn generator_failure_writes_nothing() {
    let h = harness("gen_failure", FakeGenerator::failing(), PLENTY, |_| {});
    assert!(matches!(wait(&send(&h.cache, key("item6"), Priority::View, media())), TileOutcome::Failed(reason) if reason == "fake failure"));
    assert!(files_under(&h.root).is_empty());
    assert!(h.events.lock().unwrap().iter().any(|event| matches!(event, TileEvent::Failed { item_id, .. } if item_id == "item6")));
}

#[test]
fn failed_key_is_answered_from_memory_until_its_version_changes() {
    let generator = FakeGenerator::failing();
    let h = harness("failed_memory", generator.clone(), PLENTY, |_| {});
    let failed_rows = || h.events.lock().unwrap().iter().filter(|event| matches!(event, TileEvent::Failed { .. })).count();
    let first = TileOutcome::Failed("fake failure".into());
    assert_eq!(wait(&send(&h.cache, key("item9"), Priority::View, media())), first);
    // D-6: re-mounts of the same key neither run the generator again nor add trace rows.
    for priority in [Priority::View, Priority::Ahead, Priority::View] {
        assert_eq!(wait(&send(&h.cache, key("item9"), priority, media())), first);
    }
    assert_eq!((generator.calls.load(Ordering::SeqCst), failed_rows()), (1, 1));
    // The memory is per key: another item and another version of the same item are tried.
    assert_eq!(wait(&send(&h.cache, key("item10"), Priority::View, media())), first);
    let new_version = TileKey::parse("item9", "t480", "11111111").unwrap();
    assert_eq!(wait(&send(&h.cache, new_version.clone(), Priority::View, media())), first);
    assert_eq!((generator.calls.load(Ordering::SeqCst), failed_rows()), (3, 3));
    assert_eq!(wait(&send(&h.cache, new_version, Priority::View, media())), first);
    assert_eq!(generator.calls.load(Ordering::SeqCst), 3);
    assert!(files_under(&h.root).is_empty());
}

#[test]
fn item_lookup_failures_are_not_remembered() {
    let generator = FakeGenerator::new(Duration::ZERO);
    let h = harness("lookup_retry", generator.clone(), PLENTY, |_| {});
    assert!(matches!(wait(&send(&h.cache, key("item11"), Priority::View, Resolution::Failed("store busy".into()))), TileOutcome::Failed(_)));
    // A store error says nothing about the media, so the next request resolves and generates.
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item11"), Priority::View, media()))), TileKind::Generated);
    assert_eq!(generator.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn below_20_gb_free_tiles_are_returned_uncached_and_not_written() {
    let h = harness("low_space", FakeGenerator::new(Duration::ZERO), Some(19_999_999_999), |_| {});
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item7"), Priority::View, media()))), TileKind::Uncached);
    assert!(files_under(&h.root).is_empty());
    let status = h.cache.status();
    assert!(status.writing_paused);
    assert_eq!((status.min_free_bytes, status.counters.uncached), (20_000_000_000, 1));
    assert!(h.events.lock().unwrap().iter().any(|event| matches!(
        event, TileEvent::WritesPaused { free_bytes: Some(19_999_999_999), min_free_bytes: 20_000_000_000, dir_available: true }
    )));
}

#[test]
fn unavailable_folder_returns_tiles_uncached() {
    let h = harness("no_folder", FakeGenerator::new(Duration::ZERO), PLENTY, |_| {});
    let blocker = h.root.join("a_file");
    fs::write(&blocker, b"x").unwrap();
    h.cache.set_root(blocker.join("tiles"));
    assert_eq!(ready_kind(wait(&send(&h.cache, key("item8"), Priority::View, media()))), TileKind::Uncached);
    assert_eq!(files_under(&h.root), vec![blocker]);
    assert!(h.events.lock().unwrap().iter().any(|event| matches!(event, TileEvent::WritesPaused { dir_available: false, .. })));
}

#[test]
fn view_requests_are_not_held_up_by_ahead_work() {
    let h = harness("view_first", FakeGenerator::new(Duration::from_millis(100)), PLENTY, |_| {});
    let ahead: Vec<_> = (0..20).map(|n| send(&h.cache, key(&format!("ahead{n}")), Priority::Ahead, media())).collect();
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    assert_eq!(ready_kind(wait(&send(&h.cache, key("view1"), Priority::View, media()))), TileKind::Generated);
    assert!(started.elapsed() < Duration::from_millis(1_000), "view tile took {:?}", started.elapsed());
    assert!(ahead.iter().filter(|receiver| receiver.try_recv().is_ok()).count() < 20);
}

#[test]
fn ahead_worker_starts_at_most_five_jobs_a_second() {
    let h = harness("ahead_rate", FakeGenerator::new(Duration::ZERO), PLENTY, |_| {});
    let receivers: Vec<_> = (0..30).map(|n| send(&h.cache, key(&format!("rate{n}")), Priority::Ahead, media())).collect();
    std::thread::sleep(Duration::from_millis(2_100));
    // Job starts from the `started_at_ms` of the ready rows, set when a job leaves the queue (the
    // fake's own timestamps would also include the item lookup).
    let mut started: Vec<u64> = h.events.lock().unwrap().iter().filter_map(|event| match event {
        TileEvent::Ready { started_at_ms, .. } => Some(*started_at_ms),
        _ => None,
    }).collect();
    started.sort_unstable();
    // 1,990 ms leaves room for the millisecond truncation of the row times.
    let within_two_seconds = started.iter().filter(|at| **at - started[0] < 1_990).count();
    // At most 5 a second; fewer under load (tests run in parallel) is within the budget.
    assert!((5..=10).contains(&within_two_seconds), "{within_two_seconds} ahead starts in 2 s");
    for pair in started.windows(2) {
        assert!(pair[1] - pair[0] >= 190, "ahead jobs started {} ms apart", pair[1] - pair[0]);
    }
    drop(receivers);
}

#[test]
fn a_view_request_promotes_a_queued_ahead_tile() {
    let generator = FakeGenerator::closed();
    let h = harness("promote", generator.clone(), PLENTY, |_| {});
    let _blocking = send(&h.cache, key("aheadA"), Priority::Ahead, media());
    wait_for("the ahead worker to take its job", || h.cache.status().in_progress == 1);
    let queued = send(&h.cache, key("aheadB"), Priority::Ahead, media());
    let joined = send(&h.cache, key("aheadB"), Priority::View, media());
    wait_for("a view worker to take the promoted job", || h.cache.status().in_progress == 2);
    generator.open();
    assert_eq!(ready_kind(wait(&queued)), TileKind::Generated);
    assert_eq!(ready_kind(wait(&joined)), TileKind::Generated);
}

#[test]
fn queue_of_256_then_busy() {
    let generator = FakeGenerator::closed();
    let h = harness("busy", generator.clone(), PLENTY, |_| {});
    let running: Vec<_> = (0..2).map(|n| send(&h.cache, key(&format!("run{n}")), Priority::View, media())).collect();
    wait_for("both view workers to be busy", || h.cache.status().in_progress == 2);
    let queued: Vec<_> = (0..256).map(|n| send(&h.cache, key(&format!("queued{n}")), Priority::View, media())).collect();
    assert_eq!(h.cache.status().queue_depth, 256);
    assert_eq!(wait(&send(&h.cache, key("overflow"), Priority::Ahead, media())), TileOutcome::Busy);
    assert_eq!(wait(&send(&h.cache, key("overflow2"), Priority::View, media())), TileOutcome::Busy);
    // Joining a queued key needs no queue slot.
    let joined = send(&h.cache, key("queued7"), Priority::View, media());
    assert!(joined.try_recv().is_err());
    assert_eq!(h.cache.status().counters.busy, 2);
    generator.open();
    assert_eq!(ready_kind(wait(&joined)), TileKind::Generated);
    drop((running, queued));
}

#[test]
fn shutdown_joins_within_the_timeout_with_a_slow_generator() {
    let h = harness("shutdown", FakeGenerator::new(Duration::from_secs(30)), PLENTY, |_| {});
    let running: Vec<_> = (0..2).map(|n| send(&h.cache, key(&format!("slow{n}")), Priority::View, media())).collect();
    let queued: Vec<_> = (0..3).map(|n| send(&h.cache, key(&format!("wait{n}")), Priority::View, media())).collect();
    wait_for("both view workers to be busy", || h.cache.status().in_progress == 2);
    let started = Instant::now();
    assert!(h.cache.shutdown(Duration::from_secs(2)), "every tile thread ends within 2 s");
    assert!(started.elapsed() < Duration::from_millis(2_500));
    for receiver in &queued {
        assert_eq!(wait(receiver), TileOutcome::ShuttingDown);
    }
    for receiver in &running {
        assert!(matches!(wait(receiver), TileOutcome::Failed(_)));
    }
    assert_eq!(wait(&send(&h.cache, key("late"), Priority::View, media())), TileOutcome::ShuttingDown);
}

#[test]
fn default_budgets_match_the_contract() {
    let config = voxvulgi_tiles::TileConfig::new("root".into(), "ffmpeg".into());
    assert_eq!((config.cap_bytes, config.evict_to_bytes, config.min_free_bytes), (5_000_000_000, 4_500_000_000, 20_000_000_000));
    assert_eq!((config.view_workers, config.ahead_workers, config.ahead_per_second, config.queue_capacity), (2, 1, 5, 256));
    assert_eq!(config.ffmpeg_timeout, Duration::from_secs(10));
}

fn write_aged(path: &Path, bytes: usize, age: Duration) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![0u8; bytes]).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

#[test]
fn eviction_removes_least_recently_used_tiles_only() {
    let h = harness("evict", FakeGenerator::new(Duration::ZERO), PLENTY, |config| {
        config.cap_bytes = 10_000;
        config.evict_to_bytes = 9_000;
    });
    let root = h.cache.root();
    // Twelve tiles of 1,000 bytes; tile n is n hours old, so tiles 11, 10 and 9 are oldest.
    let tiles: Vec<TileKey> = (0..12).map(|n| key(&format!("evict{n:02}"))).collect();
    for (n, tile) in tiles.iter().enumerate() {
        write_aged(&root.join(tile.relative_path()), 1_000, Duration::from_secs(3_600 * (n as u64 + 1)));
    }
    let decoy_folder = root.join(tiles[0].folder());
    let decoys = [decoy_folder.join("holiday.jpg"), root.join("loose.t480.0000abcd.jpg"), root.join("zz").join("evict99.t480.0000abcd.jpg")];
    for decoy in &decoys {
        write_aged(decoy, 50_000, Duration::from_secs(400 * 3_600));
    }
    // A tile name in the wrong fan-out folder is not a tile.
    let wrong = if tiles[1].folder() == "00" { "01" } else { "00" };
    let misplaced = root.join(wrong).join(tiles[1].file_name());
    write_aged(&misplaced, 50_000, Duration::from_secs(500 * 3_600));
    // A junction named like a fan-out folder, pointing at other files, is never followed.
    let outside = h.root.join("outside");
    let linked = (0..1_000).map(|n| key(&format!("linked{n}")))
        .find(|candidate| tiles.iter().all(|tile| tile.folder() != candidate.folder()) && candidate.folder() != wrong)
        .unwrap();
    write_aged(&outside.join(linked.file_name()), 50_000, Duration::from_secs(600 * 3_600));
    let junction = root.join(linked.folder());
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"]).arg(&junction).arg(&outside)
        .output().unwrap();
    assert!(made.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&made.stderr));
    // Stale and fresh temporaries.
    let stale_part = root.join(tiles[2].folder()).join(format!("{}.part", key("stale").file_name()));
    let fresh_part = root.join(tiles[2].folder()).join(format!("{}.part", key("fresh").file_name()));
    write_aged(&stale_part, 10, Duration::from_secs(2 * 3_600));
    write_aged(&fresh_part, 10, Duration::from_secs(60));

    let _ = h.cache.status();
    wait_for("one eviction run", || h.events.lock().unwrap().iter().any(|event| matches!(event, TileEvent::Evicted { .. })));
    let evicted = h.events.lock().unwrap().iter().find_map(|event| match event {
        TileEvent::Evicted { removed_files, removed_bytes, used_bytes_after } => Some((*removed_files, *removed_bytes, *used_bytes_after)),
        _ => None,
    });
    assert_eq!(evicted, Some((3, 3_000, 9_000)));
    for (n, tile) in tiles.iter().enumerate() {
        assert_eq!(root.join(tile.relative_path()).exists(), n < 9, "tile {n}");
    }
    for kept in decoys.iter().chain([&misplaced, &outside.join(linked.file_name()), &fresh_part]) {
        assert!(kept.exists(), "{} must stay", kept.display());
    }
    assert!(!stale_part.exists(), "a .part older than an hour is removed");
    let status = h.cache.status();
    assert!(status.index_ready);
    assert_eq!((status.used_bytes, status.tile_count), (9_000, 9));
    fs::remove_dir(&junction).unwrap();
}
