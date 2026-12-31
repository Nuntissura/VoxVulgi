import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";
import { SubscriptionSourceEditor } from "../src/components/archiver/SubscriptionSourceEditor";
import { isYoutubeSubscriptionOverview, youtubeSubscriptionStatus } from "../src/components/archiver/youtubeSubscriptionStatus";

const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost" });
Object.defineProperty(globalThis, "window", { configurable: true, value: dom.window });
Object.defineProperty(globalThis, "document", { configurable: true, value: dom.window.document });
const { cleanup, fireEvent, render } = await import("@testing-library/react");
registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const { SubscriptionStatusScreen } = await import("../src/components/archiver/SubscriptionStatusScreen");
afterEach(cleanup);

test("editing only the display name requires no link confirmation", () => {
  const saved: unknown[][] = [];
  const link = "https://www.youtube.com/@source/videos";
  const editor = render(createElement(SubscriptionSourceEditor, {
    title: "Original", sourceUrl: link, busy: false,
    onCancel: () => {}, onSave: (...args) => saved.push(args),
  }));
  const submit = editor.getByRole<HTMLButtonElement>("button", { name: "Save changes" });
  assert.equal(submit.disabled, true);
  fireEvent.change(editor.getByRole("textbox", { name: "Display name" }), { target: { value: "  Renamed  " } });
  assert.equal(submit.disabled, false);
  assert.equal(editor.queryByRole("checkbox"), null);
  fireEvent.click(submit);
  assert.deepEqual(saved, [["Renamed", link, false]]);
});

test("a replacement link must be confirmed again after it changes", () => {
  const saved: unknown[][] = [];
  const editor = render(createElement(SubscriptionSourceEditor, {
    title: "Source", sourceUrl: "https://www.youtube.com/@old/shorts", busy: false,
    onCancel: () => {}, onSave: (...args) => saved.push(args),
  }));
  const link = editor.getByRole("textbox", { name: "Source link" });
  const submit = editor.getByRole<HTMLButtonElement>("button", { name: "Save changes" });
  fireEvent.change(link, { target: { value: "https://www.youtube.com/@first/shorts" } });
  const confirmed = editor.getByRole<HTMLInputElement>("checkbox", { name: /verified.*same/ });
  assert.equal(submit.disabled, true);
  fireEvent.click(confirmed);
  assert.equal(submit.disabled, false);
  fireEvent.change(link, { target: { value: "https://www.youtube.com/@second/shorts" } });
  assert.equal(confirmed.checked, false);
  fireEvent.click(submit);
  assert.deepEqual(saved, []);
  fireEvent.click(confirmed);
  fireEvent.click(submit);
  assert.deepEqual(saved, [["Source", "https://www.youtube.com/@second/shorts", true]]);
});

test("queue states distinguish check waiting, transfer, retry and unavailable counts", () => {
  const checkedAt = 1_000_000;
  const source = {
    source_status: "normal" as const, active: true, last_checked_at_ms: checkedAt,
    last_error_at_ms: null, next_allowed_refresh_at_ms: null, refresh_interval_minutes: 60,
    last_new_found: 0, last_refresh_queued: 0,
  };
  const activity = { isRefreshing: false, queued: 0, running: 0 };
  const now = checkedAt + 10_000;
  assert.equal(youtubeSubscriptionStatus(source, activity, true, undefined, true, true, now), "waiting");
  assert.equal(youtubeSubscriptionStatus(source, { ...activity, queued: 2 }, false, undefined, true, true, now), "waiting");
  assert.equal(youtubeSubscriptionStatus(source, { ...activity, isRefreshing: true }, false, undefined, true, true, now), "checking");
  assert.equal(youtubeSubscriptionStatus(source, { ...activity, running: 1 }, true, undefined, true, true, now), "downloading");
  assert.equal(youtubeSubscriptionStatus(source, activity, false, "app", true, true, now), "retrying");
  assert.equal(youtubeSubscriptionStatus(source, activity, false, "you", true, true, now), "attention");
  assert.equal(youtubeSubscriptionStatus({ ...source, active: false }, activity, true, undefined, true, true, now), "stopped");
  assert.equal(youtubeSubscriptionStatus(source, activity, false, undefined, true, true, now), "up_to_date");
  assert.equal(youtubeSubscriptionStatus(source, activity, false, undefined, true, true, now + 60 * 60_000), "last_checked");
  assert.equal(youtubeSubscriptionStatus(source, activity, false, undefined, false, true, now), "last_checked");
  assert.equal(youtubeSubscriptionStatus({ ...source, last_refresh_queued: null }, activity, false, undefined, true, true, now), "last_checked");
  assert.equal(youtubeSubscriptionStatus({ ...source, last_checked_at_ms: null }, activity, false, undefined, false, true, now), "unknown");
});

test("the backend overview can omit library counts but cannot omit canonical queue counts", () => {
  const response = { library_counts: null, checks_queued: 490, checks_running: 0, downloads_queued: 26_531, downloads_running: 0, queued_check_ids: ["a"] };
  assert.equal(isYoutubeSubscriptionOverview(response), true);
  assert.equal(isYoutubeSubscriptionOverview({ ...response, library_counts: { a: 106 } }), true);
  assert.equal(isYoutubeSubscriptionOverview({ ...response, checks_queued: NaN }), false);
  assert.equal(isYoutubeSubscriptionOverview({ ...response, library_counts: { a: -1 } }), false);
});

test("the header shows queued checks separately from running checks and keeps stale totals identified", () => {
  const host = document.createElement("div");
  host.id = "voxvulgi-module-status";
  document.body.append(host);
  const props = {
    known: true, loadingFailed: false, total: 413, eligible: 410,
    queue: { checks_queued: 490, checks_running: 0, downloads_queued: 26_531, downloads_running: 0, library_counts: null, queued_check_ids: [] },
    queueError: false, needsYourAction: 0, appIsRetrying: 0, lastSyncLabel: "23h ago",
    breakdown: [], activeFilter: null, onFilter: () => {}, summaryError: null, projectionNotice: null,
  };
  const ui = render(createElement(SubscriptionStatusScreen, props));
  const values = [...host.querySelectorAll("dt")].map((label) => [label.textContent, label.nextElementSibling?.textContent]);
  assert.deepEqual(values, [["Checks waiting", "490"], ["Checking", "0"], ["Videos waiting", (26_531).toLocaleString()], ["Downloads running", "0"]]);
  ui.rerender(createElement(SubscriptionStatusScreen, { ...props, queueError: true }));
  assert.match(host.textContent ?? "", /Last confirmed queue counts/);
  ui.rerender(createElement(SubscriptionStatusScreen, { ...props, queue: null, queueError: true }));
  assert.match(host.textContent ?? "", /Queue counts unavailable/);
  assert.equal(host.querySelectorAll("dt").length, 0);
  ui.unmount();
  host.remove();
});
