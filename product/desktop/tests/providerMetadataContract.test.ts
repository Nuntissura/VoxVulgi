import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { readEngineSource } from "./support/desktopBackendSource.ts";

const desktopRoot = path.resolve(import.meta.dirname, "..");
const repoRoot = path.resolve(desktopRoot, "..", "..");
const jobsSource = readEngineSource();
const jobsPageSource = fs.readFileSync(path.join(desktopRoot, "src", "pages", "JobsPage.tsx"), "utf8");
const libraryPageSource = fs.readFileSync(path.join(desktopRoot, "src", "pages", "LibraryPage.tsx"), "utf8");
const sharedSource = fs.readFileSync(path.join(desktopRoot, "src", "lib", "providerMetadata.ts"), "utf8");

test("provider enumeration is strict UTF-8 JSON rather than delimiter or lossy title parsing", () => {
  // WP-0354: the SurrealDB source refresh asks yt-dlp through `flat_metadata_args`, parses its
  // answer in `parse_flat_playlist_items` and stores what it reported about each entry in
  // `persist_flat_enumeration_metadata`; the SQLite `expand_yt_dlp_entries_with_sleep` and
  // `parse_ytdlp_flat_json_entries` are gone with the SQLite runner.
  const argsStart = jobsSource.indexOf("fn flat_metadata_args(");
  const argsEnd = jobsSource.indexOf("fn observed_source_title(", argsStart);
  assert.ok(argsStart >= 0 && argsEnd > argsStart, "enumeration argument boundary must remain locatable");
  const args = jobsSource.slice(argsStart, argsEnd);
  assert.match(args, /"--encoding",\s*"utf-8",/);
  assert.match(args, /"--print-json",/);
  const start = jobsSource.indexOf("fn parse_flat_playlist_items(");
  const end = jobsSource.indexOf("fn json_non_empty(", start);
  assert.ok(start >= 0 && end > start, "enumeration boundary must remain locatable");
  const boundary = jobsSource.slice(start, end);
  assert.match(boundary, /serde_json::from_slice/);
  assert.doesNotMatch(boundary, /from_utf8_lossy/);
  assert.doesNotMatch(boundary, /split_once\('\t'\)/);
  const parserStart = jobsSource.indexOf("fn persist_flat_enumeration_metadata(");
  assert.ok(parserStart >= start && parserStart < end, "flat metadata boundary must remain locatable");
  const parserBoundary = jobsSource.slice(parserStart, end);
  // One enumeration write of the whole index, in bounded atomic chunks; never one write per entry.
  assert.match(parserBoundary, /"flat_enumeration"/);
  assert.match(parserBoundary, /sink\.upsert_enumeration\(observations\)\?/);
  assert.doesNotMatch(parserBoundary, /sink\.upsert\(/);
  assert.match(jobsSource, /pub\(crate\) const ENUMERATION_METADATA_CHUNK_SIZE: usize = 16;/);
  assert.match(
    jobsSource,
    /let chunk = pending\.by_ref\(\)\.take\(ENUMERATION_METADATA_CHUNK_SIZE\)\.collect::<Vec<_>>\(\);[\s\S]{0,200}self\.upsert_provider_metadata_batch\(paths, chunk\)\?/,
  );
});

test("Jobs exposes canonical title provenance instead of flattening every title to one claim", () => {
  assert.match(sharedSource, /target_title_provenance\?: TitleProvenance \| null/);
  assert.match(sharedSource, /case "canonical_remote":[\s\S]*Canonical provider title/);
  assert.match(sharedSource, /case "stable_provider_id":[\s\S]*Provider ID fallback/);
  assert.match(jobsPageSource, /titleProvenanceLabel\(job\.target_title_provenance\)/);
  assert.match(jobsPageSource, /job\.target_title_problem/);
});

test("Media Library consumes the same canonical provenance vocabulary", () => {
  assert.match(sharedSource, /CanonicalLibraryTitleProjection/);
  // WP-0354: the WP-0340 rework moved the `LibraryItem` type out of LibraryPage.tsx into
  // components/archiver/libraryTypes.ts; the page imports it from there, and the Media Library
  // inspector renders the same provenance label and title problem.
  const libraryTypesSource = fs.readFileSync(path.join(desktopRoot, "src", "components", "archiver", "libraryTypes.ts"), "utf8");
  const inspectorSource = fs.readFileSync(path.join(desktopRoot, "src", "components", "archiver", "MediaLibraryInspector.tsx"), "utf8");
  assert.match(libraryTypesSource, /import type \{ CanonicalLibraryTitleProjection \} from "\.\.\/\.\.\/lib\/providerMetadata";/);
  assert.match(libraryTypesSource, /export type LibraryItem = CanonicalLibraryTitleProjection & \{/);
  assert.match(libraryPageSource, /import type \{ LibraryItem \} from "\.\.\/components\/archiver\/libraryTypes";/);
  assert.doesNotMatch(libraryPageSource, /\btype LibraryItem =/, "LibraryPage must not redefine the library row outside the canonical projection");
  assert.match(libraryPageSource, /titleProvenanceLabel\(item\.title_provenance\)/);
  assert.match(libraryPageSource, /item\.title_problem/);
  assert.match(inspectorSource, /titleProvenanceLabel\(item\.title_provenance\)/);
  assert.match(inspectorSource, /item\.title_problem/);
});

test("single downloads ingest prefixed JSON from raw bytes before lossy path handling", () => {
  const start = jobsSource.indexOf("fn ingest_ytdlp_download_metadata(");
  // WP-0354: the function now ends at the next one in jobs.rs; the SQLite title stamp that
  // followed it is gone. It stores through the sink of the attempt its worker executes.
  const end = jobsSource.indexOf("fn extract_instagram_item_media_urls(", start);
  assert.ok(start >= 0 && end > start, "single-download metadata boundary must remain locatable");
  const boundary = jobsSource.slice(start, end);
  assert.match(boundary, /serde_json::from_slice/);
  assert.match(boundary, /VV_MEDIA_POST:/);
  assert.doesNotMatch(boundary, /from_utf8_lossy/);
  assert.match(boundary, /"single_download"/);
  assert.match(boundary, /sink\.upsert\(observation\)\?/);
  // The line printed before the transfer is stored too, so a failed attempt still publishes it.
  assert.match(jobsSource, /if line\.starts_with\(b"VV_MEDIA_PRE:"\) \{\s*if let Some\(sink\) = metadata_sink\.as_deref\(\)/);
  // The store keeps the SQLite precedence: a higher class wins, the same class only when newer.
  assert.match(jobsSource, /\$entry\.rank > \$key\.quality_rank \{ 'higher_quality' \}/);
  assert.match(jobsSource, /'same_quality_equal_timestamp_rejected'/);
  assert.doesNotMatch(jobsSource, /provider_metadata_retired/);
});
