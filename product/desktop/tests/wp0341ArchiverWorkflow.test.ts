import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { LibraryItem } from "../src/components/archiver/libraryTypes";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) return { format: "module", source: "", shortCircuit: true };
    return nextLoad(url, context);
  },
});

const { SubscriptionEntry } = await import("../src/components/archiver/SubscriptionEntry");
const { ArchiverLaneTabs } = await import("../src/components/archiver/ArchiverLaneTabs");
const { SubscriptionTools } = await import("../src/components/archiver/SubscriptionTools");
const { MediaLibraryTools } = await import("../src/components/archiver/MediaLibraryTools");
const { LibraryResultNavigation } = await import("../src/components/archiver/LibraryResultNavigation");
const { ImageSubscriptions } = await import("../src/components/archiver/ImageSubscriptions");
const { SubscriptionMedia } = await import("../src/components/archiver/SubscriptionMedia");
const { MediaDestination } = await import("../src/components/archiver/MediaDestination");
const { SubscriptionIndexSummary } = await import("../src/components/archiver/SubscriptionIndexStatus");
const { MediaLibraryRow } = await import("../src/components/archiver/MediaLibraryRow");
const { FileDeletionResults } = await import("../src/components/archiver/FileDeletionResults");

const entryProps = {
  sourceUrl: "https://www.youtube.com/playlist?list=canonical-playlist",
  onSourceUrlChange: () => {},
  editing: false,
  busy: false,
  onSubmit: () => {},
  onSaveOnly: () => {},
  onClear: () => {},
  children: createElement("label", null, "Optional name"),
};

test("a new subscription exposes its playlist field and indexing action before collapsed settings", () => {
  const html = renderToStaticMarkup(createElement(SubscriptionEntry, entryProps));
  const settings = html.indexOf("<details");
  assert.ok(html.indexOf('aria-label="Subscription source URL"') < settings);
  assert.ok(html.indexOf('data-agent-action-id="subscriptions.subscribe-and-index"') < settings);
  assert.ok(html.indexOf("Optional name") > settings);
  assert.ok(html.indexOf("Save without checking") > settings);
  assert.doesNotMatch(html, /<details[^>]*\bopen\b/);
});

test("editing retains save-only identity and cannot present Subscribe and index", () => {
  const html = renderToStaticMarkup(createElement(SubscriptionEntry, { ...entryProps, editing: true }));
  assert.match(html, /data-agent-action-id="subscriptions\.save"/);
  assert.match(html, /Saving changes does not start a check or download/);
  assert.doesNotMatch(html, /subscriptions\.subscribe-and-index/);
});

test("submitting the primary subscription form invokes its action without navigating", () => {
  let submitted = 0;
  let prevented = false;
  const view = SubscriptionEntry({ ...entryProps, onSubmit: () => { submitted += 1; } });
  view.props.onSubmit({ preventDefault: () => { prevented = true; } });
  assert.equal(submitted, 1);
  assert.equal(prevented, true);
});

test("blank and busy subscription forms disable their primary action", () => {
  for (const props of [{ sourceUrl: "  " }, { busy: true }]) {
    const html = renderToStaticMarkup(createElement(SubscriptionEntry, { ...entryProps, ...props }));
    assert.match(html, /<button type="submit" disabled=""/);
  }
});

test("the download selector has two primary lanes and an independently named browse action", () => {
  const html = renderToStaticMarkup(createElement(ArchiverLaneTabs, {
    label: "Instagram Archiver workflow",
    actionPrefix: "archiver.instagram.lane",
    lane: "subscriptions",
    onSingles: () => {},
    onSubscriptions: () => {},
    browse: createElement("button", { type: "button" }, "Browse saved media"),
  }));
  assert.match(html, />Singles<\/button>/);
  assert.match(html, /aria-pressed="true"[^>]*>Subscriptions<\/button>/);
  assert.match(html, /<\/div><button type="button">Browse saved media/);
});

test("Video Archiver has an independently selected read-only Activity tab", () => {
  const html = renderToStaticMarkup(createElement(ArchiverLaneTabs, {
    label: "Video Archiver workflow",
    actionPrefix: "archiver.video.lane",
    lane: "activity",
    onSingles: () => {},
    onSubscriptions: () => {},
    onActivity: () => {},
  }));
  assert.match(html, /aria-selected="true".*aria-controls="video-archiver-activity-panel".*data-agent-effect-class="read_only">Activity/);
  assert.match(html, /aria-selected="false".*>Subscriptions/);
});

test("search stays visible while filter controls are collapsed", () => {
  const html = renderToStaticMarkup(createElement(SubscriptionTools, {
    search: "playlist",
    onSearchChange: () => {},
    busy: false,
    actions: createElement("button", { type: "button" }, "Check all"),
    children: createElement("select", { "aria-label": "Status filter" }),
  }));
  assert.ok(html.indexOf('aria-label="Search all saved subscriptions"') < html.indexOf("<details"));
  assert.ok(html.indexOf('aria-label="Status filter"') > html.indexOf("<details"));
  assert.doesNotMatch(html, /<details[^>]*\bopen\b/);
});

test("the media collection exposes its search before optional filters", () => {
  const html = renderToStaticMarkup(createElement(MediaLibraryTools, {
    query: "beyond the first page",
    onQueryChange: () => {},
    busy: false,
    children: createElement("select", { "aria-label": "Media type" }),
  }));
  assert.ok(html.indexOf('aria-label="Search all saved media"') < html.indexOf("<details"));
  assert.ok(html.indexOf('aria-label="Media type"') > html.indexOf("<details"));
});

test("result navigation exposes complete counts and both neighboring pages after the first 200", () => {
  const html = renderToStaticMarkup(createElement(LibraryResultNavigation, {
    offset: 200,
    count: 200,
    total: 1349,
    loading: false,
    hasMore: true,
    actionPrefix: "library.page",
    onPrevious: () => {},
    onNext: () => {},
  }));
  assert.match(html, /Showing 201–400 of 1349 matches/);
  assert.match(html, /data-agent-action-id="library\.page\.previous"/);
  assert.match(html, /data-agent-action-id="library\.page\.next"/);
  assert.doesNotMatch(html, /disabled/);
});

test("an empty canonical result never displays an impossible result range", () => {
  const html = renderToStaticMarkup(createElement(LibraryResultNavigation, {
    offset: 0,
    count: 0,
    total: 0,
    loading: false,
    hasMore: false,
    actionPrefix: "library.page",
    onPrevious: () => {},
    onNext: () => {},
  }));
  assert.match(html, /Showing 0–0 of 0 matches/);
  assert.equal((html.match(/disabled=""/g) ?? []).length, 2);
});

test("recurring images expose their primary paste action and a separate source list", () => {
  const html = renderToStaticMarkup(createElement(ImageSubscriptions, {
    visible: false,
    defaultFolder: "host-image-folder",
    activity: null,
  }));
  assert.ok(html.indexOf('data-agent-action-id="archiver.images.subscription.source-url"') < html.indexOf("<details"));
  assert.ok(html.indexOf('data-agent-action-id="archiver.images.subscription.subscribe-and-index"') < html.indexOf("<details"));
  assert.match(html, /aria-label="Image source selection actions"/);
  assert.match(html, /aria-label="All matching image sources"/);
  assert.doesNotMatch(html, /Image source pages|subscription\.page\.next/);
  assert.match(html, /Source type/);
  assert.doesNotMatch(html, /subscriptions are not available/);
});

test("a subscription media view exposes full-scope search, lifecycle views and a complete scroll surface", () => {
  const html = renderToStaticMarkup(createElement(SubscriptionMedia, {
    subscriptionId: "canonical-source",
    revision: 0,
    deleteMode: "trash",
    onDeleteModeChange: () => {},
    onOpen: async () => {},
    onReveal: async () => {},
    onDelete: async () => true,
    onRestore: async () => true,
  }));
  assert.match(html, /data-agent-action-id="subscriptions\.media\.search"/);
  assert.match(html, /<option value="available"[^>]*>Downloaded/);
  assert.match(html, /<option value="pending">Downloading and waiting/);
  assert.match(html, /<option value="operator_deleted">Deleted/);
  assert.match(html, /Loading subscription media/);
  assert.match(html, /aria-label="Complete subscription media"/);
  assert.match(html, /data-agent-scroll-region="true"/);
  assert.doesNotMatch(html, /subscriptions\.media\.page\.(next|previous)/);
});

test("host download labels compare the actual file path with the backend-owned folder boundary", () => {
  const inside = renderToStaticMarkup(createElement(MediaDestination, { path: "C:\\Users\\operator\\Downloads\\VoxVulgi\\saved.mkv", hostDownloads: "c:/users/operator/downloads" }));
  const sibling = renderToStaticMarkup(createElement(MediaDestination, { path: "C:/Users/operator/Downloads-old/saved.mkv", hostDownloads: "C:/Users/operator/Downloads" }));
  assert.match(inside, /Host Downloads/);
  assert.doesNotMatch(sibling, /Host Downloads/);
});

test("index completion shows held and partial ordering without claiming the videos downloaded", () => {
  const html = renderToStaticMarkup(createElement(SubscriptionIndexSummary, { receipt: {
    job_id: "refresh-flight",
    subscription_id: "canonical-source",
    source_title: "Observed playlist title",
    phase: "complete",
    source_complete: true,
    ordering_complete: false,
    partial_reason: null,
    requested_limit: null,
    effective_limit: null,
    canary_only: false,
    discovered: 2501,
    eligible: 2499,
    resolved_dates: 2499,
    queued: 2499,
    held: 2,
    held_items: [{ media_id: "unknown-date", url: "https://example.com/video", title: "Undated video", reason: "Publication date unavailable" }],
    last_error: null,
    updated_at_ms: 1,
  } }));
  assert.match(html, /2501 found/);
  assert.match(html, /2 held for review/);
  assert.match(html, /All available source entries indexed/);
  assert.match(html, /Publication ordering is not fully resolved/);
  assert.match(html, /Indexing does not mean every video has downloaded/);
});

test("compact media rows keep title, selection and status visible while deferring metadata and preview", () => {
  const item: LibraryItem = {
    id: "canonical-video", title: "A saved video", created_at_ms: 1,
    source_type: "youtube", source_uri: "https://www.youtube.com/watch?v=canonical",
    media_path: "C:/Users/operator/Downloads/saved.mkv", duration_ms: 12000,
    width: 1920, height: 1080, container: "matroska", video_codec: "h264", audio_codec: "aac",
    thumbnail_path: "cached-thumbnail", file_status: "available", file_status_changed_at_ms: null,
    file_status_change_source: null, file_delete_method: null, file_redownload_authorized_job_id: null,
  };
  const html = renderToStaticMarkup(createElement(MediaLibraryRow, {
    item, selected: true, favorite: false, busy: false, opening: false,
    duration: "00:12", provider: "YouTube", hostDownloads: "C:/Users/operator/Downloads",
    onSelect: () => {}, onFavorite: () => {}, onOpen: () => {}, onInspect: () => {},
  }));
  assert.match(html, /role="row" class="media-library-compact-row is-selected"/);
  assert.match(html, /A saved video/);
  assert.match(html, /00:12/);
  assert.match(html, /In library/);
  assert.match(html, /Host Downloads/);
  assert.match(html, /data-agent-action-id="library.item.inspect.canonical-video"/);
  assert.doesNotMatch(html, /preview-must-stay-unmounted|h264|Canonical provider title|<article/);
});

test("completed deletion batches retain their complete outcome count and scrollable review list", () => {
  const html = renderToStaticMarkup(createElement(FileDeletionResults, { receipts: [{
    mode: "permanent", requested: 2, deleted: 1, already_deleted: 0, failed: 1,
    results: [
      { item_id: "deleted-file", title: "Removed item", media_path: "host/saved.jpg", outcome: "deleted", message: "File removed" },
      { item_id: "failed-file", title: "Locked item", media_path: "host/locked.mkv", outcome: "failed", message: "File is busy" },
    ],
  }] }));
  assert.match(html, /2 recorded outcomes/);
  assert.match(html, /aria-label="All file deletion outcomes"/);
  assert.match(html, /data-total-count="2"/);
  assert.match(html, /data-agent-scroll-region="true"/);
  assert.match(html, /even if a later batch fails/);
});
