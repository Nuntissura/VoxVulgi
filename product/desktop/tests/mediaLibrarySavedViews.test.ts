import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";
import type { MediaLibraryView } from "../src/components/archiver/MediaLibrarySavedViews";

const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://tauri.localhost" });
for (const [name, value] of Object.entries({
  window: dom.window, document: dom.window.document, navigator: dom.window.navigator,
  HTMLElement: dom.window.HTMLElement, Event: dom.window.Event,
})) Object.defineProperty(globalThis, name, { configurable: true, value });

const { mockIPC } = await import("@tauri-apps/api/mocks");
const { render, fireEvent, cleanup } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist");
const { MediaLibrarySavedViews } = await import("../src/components/archiver/MediaLibrarySavedViews");

test("a named saved view persists the complete library scope and reapplies it after remount", async () => {
  const persisted = {
    schema_version: 1,
    revision: 1,
    values: new Map<string, string>(),
    migration: { status: "isolated_new", origin: "isolated", legacy_key_count: 0 },
  };
  const snapshot = () => ({ ...persisted, values: Object.fromEntries(persisted.values) });
  mockIPC((command, args) => {
    if (command === "desktop_ui_preferences_snapshot") return snapshot();
    assert.equal(command, "desktop_ui_preferences_set");
    assert.ok(args && typeof args === "object" && "key" in args && "value" in args && "expected" in args);
    assert.equal(typeof args.key, "string");
    assert.equal(typeof args.value, "string");
    assert.deepEqual(args.expected, { value: null });
    if (typeof args.key !== "string" || typeof args.value !== "string") throw new Error("Invalid preference");
    persisted.values.set(args.key, args.value);
    persisted.revision++;
    return { persisted: true, notification_delivered: false, key: args.key, value: args.value, revision: persisted.revision, snapshot: snapshot() };
  }, { shouldMockEvents: true });
  await hydrateUiPreferences();
  const view: MediaLibraryView = {
    search: "도리", type: "video", source: "youtube", fileStatus: "all", group: "container", layout: "cards",
    sort: "title", direction: "asc", singles: "mixed", singleVideoOnly: false,
    availability: "missing", subscriptionId: "playlist-one", dateFrom: "2026-11-01", dateThrough: "2026-11-10",
  };
  const saved = render(createElement(MediaLibrarySavedViews, { current: view, onApply: () => {} }));
  try {
    fireEvent.click(saved.getByText("Saved views"));
    fireEvent.change(saved.getByRole("textbox", { name: "Name for current view" }), { target: { value: "Playlist follow-up" } });
    fireEvent.click(saved.getByRole("button", { name: "Save current view" }));
    await saved.findByRole("button", { name: "Playlist follow-up" });
    assert.deepEqual(JSON.parse(persisted.values.get("voxvulgi.v1.library.saved_views") ?? "null"), [{ name: "Playlist follow-up", view }]);
    saved.unmount();
    const selections: MediaLibraryView[] = [];
    const restored = render(createElement(MediaLibrarySavedViews, { current: { ...view, search: "" }, onApply: (value) => selections.push(value) }));
    fireEvent.click(restored.getByText("Saved views"));
    fireEvent.click(restored.getByRole("button", { name: "Playlist follow-up" }));
    assert.deepEqual(selections, [view]);
  } finally {
    cleanup();
  }
});
