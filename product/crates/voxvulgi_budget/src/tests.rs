//! Tests of the day budget and the reservation table over a store that answers one day row. The
//! table is one per process, so every test uses caller names of its own.

use std::sync::Mutex;

use serde_json::{json, Value};
use voxvulgi_kernel::{StoreError, StorePort};

use super::*;

/// 2026-12-14T10:00:00Z.
const NOW: i64 = 1_797_242_400_000;

/// Answers the day row with `pages` used; `on_read` runs inside every read.
struct Day<'a> {
    pages: Mutex<u64>,
    on_read: Box<dyn Fn() + Send + Sync + 'a>,
    fail: bool,
}

impl<'a> Day<'a> {
    fn with(pages: u64, on_read: impl Fn() + Send + Sync + 'a) -> Day<'a> {
        Day { pages: Mutex::new(pages), on_read: Box::new(on_read), fail: false }
    }
    fn of(pages: u64) -> Day<'static> {
        Day::with(pages, || {})
    }
}

impl StorePort for Day<'_> {
    fn read(&self, sql: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        assert!(sql == READ_DAY_SQL || sql == READ_SITE_DAY_SQL, "{sql}");
        (self.on_read)();
        if self.fail {
            return Err(StoreError::Slow("planted".into()));
        }
        Ok(vec![json!([{"rev": 1, "sources_added": 0, "pages": *self.pages.lock().unwrap()}])])
    }
    fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        unreachable!("a reservation writes nothing")
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

fn take(port: &dyn StorePort, name: &str, a_day: u64) -> Result<Reserved, SbError> {
    reserve(port, name, true, PAGES, a_day, MAX_IN_FLIGHT, NOW)
}

fn refusal(result: Result<Reserved, SbError>) -> (ErrorCode, String, Option<u64>) {
    refusal_of(result)
}

fn refusal_of<T: std::fmt::Debug>(result: Result<T, SbError>) -> (ErrorCode, String, Option<u64>) {
    let error = result.unwrap_err();
    (error.code, error.message, error.retry_after_ms)
}

#[test]
fn wp0373_day_and_reset() {
    // 2026-12-14T23:59:59.000Z
    let now = 1_797_292_799_000;
    assert_eq!(utc_day(now), 20261214);
    assert_eq!(reset_ms(now), now + 1_000);
    assert_eq!(utc_day(reset_ms(now)), 20261215);
    assert_eq!(reset_ms(reset_ms(now)), reset_ms(now) + DAY_MS, "midnight itself resets a day later");
    let error = too_many(SOURCES_ADDED, SOURCES_ADDED_A_DAY, now);
    assert_eq!((error.code, error.retry_after_ms), (ErrorCode::TooMany, Some(1_000)));
    assert_eq!(error.message, "The day budget sources_added (50 a day) is used up; it resets at 2026-12-15T00:00:00Z.");
    // one key per caller and day; a name that looks like a record id gives a plain key; a
    // declared name never has a seat's key
    let key = day_key("codex:agent1", true, 20261214);
    assert!(key.starts_with("toolbox_day.seat.") && key.ends_with(".20261214") && key.len() == "toolbox_day.seat.".len() + 32 + 9 && !key.contains(':'));
    assert_ne!(key, day_key("codex:agent2", true, 20261214));
    assert_ne!(key, day_key("codex:agent1", true, 20261215));
    let declared = day_key("codex:agent1", false, 20261214);
    assert!(declared.starts_with("toolbox_day.token.") && declared != key);
    assert_eq!((DayRow { rev: 3, sources_added: 2, pages: 7, ..DayRow::default() }.used(PAGES), DayRow { rev: 3, sources_added: 2, pages: 7, ..DayRow::default() }.used(SOURCES_ADDED)), (7, 2));
    assert_eq!(input::site_record_key("localhost:8080").len(), 64);
}

#[test]
fn wp0373_at_most_two_reads_of_a_caller_run_at_once() {
    let day = Day::of(0);
    let (a, b) = (take(&day, "flight-seat", 1_000).unwrap(), take(&day, "flight-seat", 1_000).unwrap());
    // the third is BUSY with a short wait and costs nothing; another caller and a declared name are not held by it
    assert_eq!(refusal(take(&day, "flight-seat", 1_000)), (ErrorCode::Busy, "This caller already has 2 reads running; ask again when one has ended.".to_owned(), Some(3_000)));
    assert!(take(&day, "flight-seat-2", 1_000).is_ok());
    assert!(reserve(&day, "flight-seat", false, PAGES, 1_000, MAX_IN_FLIGHT, NOW).is_ok());
    drop(a);
    let c = take(&day, "flight-seat", 1_000).unwrap();
    assert_eq!(refusal(take(&day, "flight-seat", 1_000)).0, ErrorCode::Busy);
    drop((b, c));
    // nothing is left of a caller whose reads ended; a refusal for the day leaves no running read behind
    assert!(table().flights.keys().all(|k| k != &who("flight-seat", true)));
    for _ in 0..4 {
        assert_eq!(refusal(take(&Day::of(5), "flight-seat", 5)).0, ErrorCode::TooMany);
    }
    assert!(take(&day, "flight-seat", 1_000).is_ok());
    // a store that does not answer: the error, and the running read is given back
    let slow = Day { fail: true, ..Day::of(0) };
    for _ in 0..4 {
        assert_eq!(refusal(take(&slow, "flight-seat", 1_000)).0, ErrorCode::StoreSlow);
    }
    assert!(take(&day, "flight-seat", 1_000).is_ok());
}

#[test]
fn wp0373_the_last_unit_is_never_said_to_be_used_up_while_it_is_only_held() {
    // one unit left: the first call holds it; the second is BUSY (the day is not used up), not TOO_MANY
    let day = Day::of(4);
    let first = take(&day, "edge-seat", 5).unwrap();
    assert_eq!(refusal(take(&day, "edge-seat", 5)), (ErrorCode::Busy, "The rest of today's pages budget is held by reads that are still running; ask again in a few seconds.".to_owned(), Some(3_000)));
    // the first call ends without a request: its unit is back
    drop(first);
    let again = take(&day, "edge-seat", 5).unwrap();
    // it sends its request and counts its unit; the store now says five: used up
    *day.pages.lock().unwrap() = 5;
    again.counted();
    drop(again);
    assert_eq!(refusal(take(&day, "edge-seat", 5)), (ErrorCode::TooMany, "The day budget pages (5 a day) is used up; it resets at 2026-12-15T00:00:00Z.".to_owned(), Some(14 * 3_600_000)));
}

#[test]
fn wp0373_the_day_row_is_read_outside_the_lock_and_a_stale_read_cannot_pass_the_last_unit() {
    // While B's read of the day row is on its way, A counts the last unit and ends. B read "4 of 5"
    // before A's commit; the unit A counted since is added, so B does not pass.
    let quiet = Day::of(4);
    let a = Mutex::new(Some(take(&quiet, "stale-seat", 5).unwrap()));
    let racing = Day::with(4, || {
        // another test may hold the table for a moment; this thread holding it would never let go
        assert!((0..10_000).any(|_| TABLE.try_lock().is_ok() || { std::thread::yield_now(); false }), "no lock is held while the store is read");
        if let Some(unit) = a.lock().unwrap().take() {
            unit.counted();
        }
    });
    assert_eq!(refusal(take(&racing, "stale-seat", 5)).0, ErrorCode::Busy);
    // the next call reads the row as the store has it now
    assert_eq!(refusal(take(&Day::of(5), "stale-seat", 5)).0, ErrorCode::TooMany);
    // counters of an earlier day are forgotten once nothing holds them
    let key = format!("{}.{PAGES}", day_key("stale-seat", true, 20261214));
    assert!(table().units.contains_key(&key));
    assert!(reserve(&Day::of(0), "stale-seat", true, PAGES, 5, MAX_IN_FLIGHT, NOW + DAY_MS).is_ok());
    assert!(!table().units.contains_key(&key));
}

#[test]
fn wp0373_agents_page_reads_at_one_site_stop_at_the_site_limit() {
    assert_eq!(SITE_PAGES_A_DAY, 1_000);
    let key = site_day_key("cap.example.com:8443", 20261214);
    assert!(key.starts_with("toolbox_site_day.") && key.ends_with(".20261214") && key.len() == "toolbox_site_day.".len() + 32 + 9 && !key.contains(':'));
    assert_ne!(key, site_day_key("cap.example.com", 20261214));
    // the site's day row holds the limit: TOO_MANY with the site and the reset time
    let error = reserve_site(&Day::of(1_000), "cap.example.com", SITE_PAGES_A_DAY, NOW).unwrap_err();
    assert_eq!((error.code, error.message.as_str(), error.retry_after_ms), (ErrorCode::TooMany, "Agents have read 1000 pages at cap.example.com today, the limit for one site; it resets at 2026-12-15T00:00:00Z.", Some(14 * 3_600_000)));
    // one read left: the first holds it, a second at the same moment is BUSY, not TOO_MANY; given back, it is free again
    let day = Day::of(4);
    let first = reserve_site(&day, "cap-2.example.com", 5, NOW).unwrap();
    assert_eq!(refusal_of(reserve_site(&day, "cap-2.example.com", 5, NOW)), (ErrorCode::Busy, "The rest of today's page reads at cap-2.example.com is held by reads that are still running; ask again in a few seconds.".to_owned(), Some(3_000)));
    assert!(reserve_site(&day, "cap-3.example.com", 5, NOW).is_ok(), "another site has its own day");
    drop(first);
    let again = reserve_site(&day, "cap-2.example.com", 5, NOW).unwrap();
    *day.pages.lock().unwrap() = 5;
    again.counted();
    drop(again);
    assert_eq!(refusal_of(reserve_site(&day, "cap-2.example.com", 5, NOW)).0, ErrorCode::TooMany);
}

#[test]
fn wp0373_a_page_is_held_while_it_is_read() {
    let (store, other) = (Day::of(0), Day::of(0));
    let held = hold_page(&store, "0123abcd").expect("free");
    assert!(hold_page(&store, "0123abcd").is_none(), "the same page of the same store is being read");
    assert!(hold_page(&store, "0123abcd").is_none(), "a refused reader must not release the first reader's hold");
    assert!(hold_page(&store, "0123abce").is_some() && hold_page(&other, "0123abcd").is_some(), "another page, and the same page of another store, are free");
    drop(held);
    assert!(hold_page(&store, "0123abcd").is_some());
}
