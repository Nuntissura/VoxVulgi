//! The base every Sourcebook toolbox crate shares (WP-0373): who calls ([`caller`]), the toolbox
//! clock ([`clock`]), shared input rules ([`input`]), and the callers' day budgets
//! (VV-0373-POLICY-019, VV-0373-TD-006).
//!
//! A day budget is one `sb_meta` row per caller per UTC day, with one counter per budget kind,
//! written in the same commit as the write it meters. Rows of earlier days stay (nothing in a
//! Sourcebook crate deletes). The operator's own window is not metered. A verified seat and a name
//! a bridge-token caller declared for itself have separate keys, so a token caller cannot use up a
//! seat's day. No engine, no network, no file work.

pub mod caller;
pub mod clock;
pub mod input;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::when::day_of;
use voxvulgi_kernel::{ErrorCode, SbError, StorePort};

pub use caller::Caller;

/// The budget of `sourcebook.source.add`.
pub const SOURCES_ADDED: &str = "sources_added";
pub const SOURCES_ADDED_A_DAY: u64 = 50;
/// The budget of `sourcebook.page.read`: the calls that sent a request (a cache answer costs nothing).
pub const PAGES: &str = "pages";
pub const PAGES_A_DAY: u64 = 1_000;
/// Every budget kind: the name of its counter in the day row.
pub const KINDS: [&str; 4] = [SOURCES_ADDED, PAGES, SEARCHES, VIDEOS_QUEUED];
pub const SEARCHES: &str = "searches";
pub const SEARCHES_A_DAY: u64 = 200;
pub const VIDEOS_QUEUED: &str = "videos_queued";
pub const VIDEOS_QUEUED_A_DAY: u64 = 20;
/// The reads one caller may have running at once.
pub const MAX_IN_FLIGHT: u64 = 2;
/// Agents' page reads at one site in a UTC day, all callers together: half of the host gate's
/// 2,000-page day, so the other half stays for the operator's crawl. The window is not counted.
pub const SITE_PAGES_A_DAY: u64 = 1_000;
/// The wait a BUSY of [`reserve`] names.
pub const HELD_RETRY_MS: u64 = 3_000;
const DAY_MS: i64 = 86_400_000;

pub const READ_DAY_SQL: &str = "SELECT rev, sources_added ?? 0 AS sources_added, pages ?? 0 AS pages, searches ?? 0 AS searches, videos_queued ?? 0 AS videos_queued FROM $keys.map(|$k| type::record('sb_meta', $k)) WHERE rev != NONE;";

/// What a caller used on one day (zeros without a row).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct DayRow {
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub sources_added: u64,
    #[serde(default)]
    pub pages: u64,
    #[serde(default)]
    pub searches: u64,
    #[serde(default)]
    pub videos_queued: u64,
}

impl DayRow {
    /// What is used of one budget kind.
    pub fn used(&self, kind: &str) -> u64 {
        match kind { PAGES => self.pages, SEARCHES => self.searches, VIDEOS_QUEUED => self.videos_queued, _ => self.sources_added }
    }
}

/// The UTC day `YYYYMMDD` of an instant.
pub fn utc_day(now_ms: i64) -> u32 {
    day_of(now_ms, 0)
}

/// The next UTC midnight after an instant.
pub fn reset_ms(now_ms: i64) -> i64 {
    (now_ms.div_euclid(DAY_MS) + 1) * DAY_MS
}

fn who(name: &str, verified: bool) -> String {
    format!("{}.{}", if verified { "seat" } else { "token" }, &hex::encode(Sha256::digest(name.as_bytes()))[..32])
}

/// The record key of a caller's day row: `toolbox_day.<seat|token>.<first 32 hex of SHA-256 of
/// the name>.<day>` (`seat`: a verified seat; `token`: a name a bridge-token caller declared).
pub fn day_key(name: &str, verified: bool, day: u32) -> String {
    format!("toolbox_day.{}.{day}", who(name, verified))
}

/// What agents read at one site on one day: `sb_meta:toolbox_site_day.<first 32 hex of SHA-256 of
/// the site key>.<day>`, counter `pages`, written in the commit of each read it counts.
pub const READ_SITE_DAY_SQL: &str = "SELECT pages ?? 0 AS pages FROM $keys.map(|$k| type::record('sb_meta', $k)) WHERE kind != NONE;";

pub fn site_day_key(site_key: &str, day: u32) -> String {
    format!("toolbox_site_day.{}.{day}", &hex::encode(Sha256::digest(site_key.as_bytes()))[..32])
}

pub fn read_site_day(port: &dyn StorePort, site_key: &str, day: u32) -> Result<u64, SbError> {
    let rows: Vec<DayRow> = read_at(port, READ_SITE_DAY_SQL, json!({"keys": [site_day_key(site_key, day)]}), 0)?;
    Ok(rows.first().map_or(0, |row| row.pages))
}

pub fn read_day(port: &dyn StorePort, name: &str, verified: bool, day: u32) -> Result<DayRow, SbError> {
    let rows: Vec<DayRow> = read_at(port, READ_DAY_SQL, json!({"keys": [day_key(name, verified, day)]}), 0)?;
    Ok(rows.into_iter().next().unwrap_or_default())
}

/// TOO_MANY: names the budget and its reset time; `retry_after_ms` is the time until then.
pub fn too_many(budget: &str, a_day: u64, now_ms: i64) -> SbError {
    let reset = reset_ms(now_ms);
    let day = utc_day(reset);
    let at = format!("{:04}-{:02}-{:02}T00:00:00Z", day / 10_000, day / 100 % 100, day % 100);
    SbError::new(ErrorCode::TooMany, format!("The day budget {budget} ({a_day} a day) is used up; it resets at {at}."))
        .with_retry_after((reset - now_ms).max(0) as u64)
}

fn held(sentence: String) -> SbError {
    SbError::new(ErrorCode::Busy, sentence).with_retry_after(HELD_RETRY_MS)
}

/// What the calls of this process hold of one day counter: the units of calls still running, and
/// how many units this process has counted in the store.
#[derive(Default)]
struct Unit {
    running: u64,
    counted: u64,
}

#[derive(Default)]
struct Table {
    /// By `<day key>.<kind>`.
    units: BTreeMap<String, Unit>,
    /// Reads running, by caller.
    flights: BTreeMap<String, u64>,
    /// Pages being read right now, by store and page key.
    pages: BTreeSet<String>,
}

static TABLE: Mutex<Table> = Mutex::new(Table { units: BTreeMap::new(), flights: BTreeMap::new(), pages: BTreeSet::new() });

fn table() -> MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|p| p.into_inner())
}

/// One unit of a day counter held while its call runs. Dropping it gives the unit back unless
/// the call's commit wrote it to the store and said so with [`Held::counted`] before.
#[derive(Debug)]
pub struct Held(String);

impl Held {
    /// The call's commit counted this unit in its day row.
    pub fn counted(&self) {
        if let Some(unit) = table().units.get_mut(&self.0) {
            unit.counted += 1;
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(unit) = table().units.get_mut(&self.0) {
            unit.running = unit.running.saturating_sub(1);
        }
    }
}

/// Takes one unit of the counter `unit` of `day` when `used` (read from the store with no lock
/// held), the units this process counted since `seen` was noted, and the units of calls still
/// running leave room under `a_day`.
fn take(unit: String, used: u64, seen: u64, a_day: u64, day: u32) -> Option<Held> {
    let mut table = table();
    // counters of other days that no running call holds are forgotten
    let today = format!(".{day}.");
    table.units.retain(|key, u| u.running > 0 || key.contains(&today));
    let entry = table.units.entry(unit.clone()).or_default();
    if used + entry.counted.saturating_sub(seen) + entry.running >= a_day {
        return None;
    }
    entry.running += 1;
    Some(Held(unit))
}

/// One running read of a caller and, once reserved, one unit of its day budget. A call that
/// meters itself only after its request (a page read) reserves first, so calls of one caller at
/// once cannot pass the day's last unit together. Dropping it ends the read and gives back a unit
/// that was not counted; a call that wrote its unit to the store says so with [`Reserved::counted`]
/// before that.
#[derive(Debug)]
pub struct Reserved {
    flight: String,
    unit: Option<Held>,
}

impl Reserved {
    /// The call's commit counted its unit in the day row.
    pub fn counted(&self) {
        if let Some(unit) = &self.unit {
            unit.counted();
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let mut table = table();
        let left = table.flights.get_mut(&self.flight).map(|n| {
            *n = n.saturating_sub(1);
            *n
        });
        if left == Some(0) {
            table.flights.remove(&self.flight);
        }
    }
}

/// Admits one read of a metered caller that will meter itself after its request.
///
/// - BUSY (with [`HELD_RETRY_MS`]) when the caller already has `max_in_flight` reads running; it
///   costs nothing.
/// - TOO_MANY when the day row itself holds `a_day` units of `kind`.
/// - BUSY when the day row has room but calls still running hold the rest: one of them may end
///   without a request and give its unit back, so the day is not said to be used up.
///
/// The day row is read while no lock is held. Units this process counted while that read was on
/// its way are added to what was read, so two calls can never pass the day's last unit together.
pub fn reserve(port: &dyn StorePort, name: &str, verified: bool, kind: &'static str, a_day: u64, max_in_flight: u64, now_ms: i64) -> Result<Reserved, SbError> {
    let day = utc_day(now_ms);
    let (flight, unit) = (who(name, verified), format!("{}.{kind}", day_key(name, verified, day)));
    let seen = {
        let mut table = table();
        let running = table.flights.get(&flight).copied().unwrap_or(0);
        if running >= max_in_flight {
            return Err(held(format!("This caller already has {max_in_flight} reads running; ask again when one has ended.")));
        }
        table.flights.insert(flight.clone(), running + 1);
        table.units.get(&unit).map_or(0, |u| u.counted)
    };
    let mut reserved = Reserved { flight, unit: None };
    let used = read_day(port, name, verified, day)?.used(kind);
    if used >= a_day {
        return Err(too_many(kind, a_day, now_ms));
    }
    reserved.unit = Some(take(unit, used, seen, a_day, day).ok_or_else(|| held(format!("The rest of today's {kind} budget is held by reads that are still running; ask again in a few seconds.")))?);
    Ok(reserved)
}

/// TOO_MANY for the agents' page reads at one site: names the site and the reset time.
pub fn site_too_many(site_key: &str, a_day: u64, now_ms: i64) -> SbError {
    let reset = reset_ms(now_ms);
    let day = utc_day(reset);
    let at = format!("{:04}-{:02}-{:02}T00:00:00Z", day / 10_000, day / 100 % 100, day % 100);
    SbError::new(ErrorCode::TooMany, format!("Agents have read {a_day} pages at {site_key} today, the limit for one site; it resets at {at}."))
        .with_retry_after((reset - now_ms).max(0) as u64)
}

/// Admits one agent page read at a site ([`SITE_PAGES_A_DAY`] for all callers together): TOO_MANY
/// when the site's day row holds `a_day` reads, BUSY when reads still running hold the rest. The
/// row is read with no lock held, as in [`reserve`].
pub fn reserve_site(port: &dyn StorePort, site_key: &str, a_day: u64, now_ms: i64) -> Result<Held, SbError> {
    let day = utc_day(now_ms);
    let unit = format!("{}.pages", site_day_key(site_key, day));
    let seen = table().units.get(&unit).map_or(0, |u| u.counted);
    let used = read_site_day(port, site_key, day)?;
    if used >= a_day {
        return Err(site_too_many(site_key, a_day, now_ms));
    }
    take(unit, used, seen, a_day, day).ok_or_else(|| held(format!("The rest of today's page reads at {site_key} is held by reads that are still running; ask again in a few seconds.")))
}

/// A page being read right now (one store, one page key): while it is held, a second read of the
/// same page asks for nothing.
#[derive(Debug)]
pub struct PageHeld(String);

impl Drop for PageHeld {
    fn drop(&mut self) {
        table().pages.remove(&self.0);
    }
}

/// Holds `page_key` for the store at `port` (its address tells stores of one process apart);
/// None while another read of that page runs.
pub fn hold_page(port: &dyn StorePort, page_key: &str) -> Option<PageHeld> {
    let key = format!("{:p}.{page_key}", port as *const dyn StorePort as *const u8);
    // The table is locked for this one statement only. A `PageHeld` is made only for a page that was free: one
    // made and dropped for a page already held would take the table again from its `drop` (on this thread, while
    // it is still locked) and would give up the first reader's hold.
    let free = table().pages.insert(key.clone());
    free.then(|| PageHeld(key))
}

#[cfg(test)]
mod tests;
