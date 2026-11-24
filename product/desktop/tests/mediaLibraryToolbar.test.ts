import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach } from "node:test";
import { createElement, useState } from "react";
import { JSDOM } from "jsdom";

registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost" });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });
const { cleanup, fireEvent, render, within } = await import("@testing-library/react");
const { MediaLibraryTools, MediaLibraryResultStatus } = await import("../src/components/archiver/MediaLibraryTools");
afterEach(cleanup);

test("media categories and search remain available with filters closed", () => {
  function Toolbar() {
    const [category, setCategory] = useState<"all" | "video" | "image" | "audio" | "favorites" | "other">("all");
    const [filter, setFilter] = useState("YouTube");
    return createElement(MediaLibraryTools, {
      query: "도리",
      onQueryChange: () => {},
      busy: false,
      libraryControls: {
        category,
        onCategoryChange: setCategory,
        activeFilters: filter ? [filter] : [],
        onResetFilters: () => setFilter(""),
        primaryActions: createElement("button", { type: "button" }, "Select items"),
      },
      children: createElement("label", null, "Source", createElement("select")),
    });
  }

  const ui = render(createElement(Toolbar));
  const types = within(ui.getByRole("group", { name: "Media type" }));
  assert.deepEqual(types.getAllByRole("button").map((button) => button.textContent), ["All", "Videos", "Images", "Audio", "Favorites"]);
  assert.equal(types.getByRole("button", { name: "All" }).getAttribute("aria-pressed"), "true");
  fireEvent.click(types.getByRole("button", { name: "Favorites" }));
  assert.equal(types.getByRole("button", { name: "Favorites" }).getAttribute("aria-pressed"), "true");
  assert.equal(types.getByRole("button", { name: "All" }).getAttribute("aria-pressed"), "false");
  const search = ui.getByRole("searchbox", { name: "Search all saved media" });
  assert.ok(search instanceof dom.window.HTMLInputElement);
  assert.equal(search.value, "도리");
  const filterDisclosure = ui.getByText("Filters (1)").closest("details");
  assert.equal(filterDisclosure?.open, false);
  assert.equal(filterDisclosure?.contains(ui.getByRole("button", { name: "Select items" })), false);
  fireEvent.click(ui.getByRole("button", { name: "Reset filters" }));
  assert.equal(ui.queryByText("Filters: YouTube"), null);
  assert.equal(search.value, "도리");
  assert.equal(types.getByRole("button", { name: "Favorites" }).getAttribute("aria-pressed"), "true");
});

test("pending and failed results never announce zero matches", () => {
  const ui = render(createElement(MediaLibraryResultStatus, { state: { kind: "pending", showingPrevious: true } }));
  assert.equal(ui.getByRole("status").textContent, "Searching… Showing previous results.");
  ui.rerender(createElement(MediaLibraryResultStatus, { state: { kind: "pending", showingPrevious: false } }));
  assert.equal(ui.getByRole("status").textContent, "Loading library results…");

  let retried = false;
  ui.rerender(createElement(MediaLibraryResultStatus, { state: { kind: "failed", message: "Database busy", retry: () => { retried = true; } } }));
  assert.match(ui.getByRole("alert").textContent ?? "", /Could not load media: Database busy/);
  assert.equal(ui.queryByRole("status"), null);
  fireEvent.click(ui.getByRole("button", { name: "Retry" }));
  assert.equal(retried, true);

  ui.rerender(createElement(MediaLibraryResultStatus, { state: { kind: "ready", total: 0 } }));
  assert.equal(ui.getByRole("status").textContent, "0 matching items");
  assert.equal(ui.queryByRole("alert"), null);
});
