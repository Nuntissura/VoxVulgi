import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { registerHooks } from "node:module";
import test, { afterEach, beforeEach } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { JSDOM } from "jsdom";
import type { FetchState } from "../src/features/sourcebook/FetchPausePanel.tsx";

// WP-0373 MT-03 (VV-0373-POLICY-018, VV-0373-TD-014): the pause of all Sourcebook fetching in Options > Diagnostics, against
// a fake sourcebook_invoke with the backend's shapes: sourcebook.fetch.state answers {paused, actor, verified, updated_at_ms};
// sourcebook.fetch.pause takes {paused} with an operation id and answers {paused}. Node 24.
registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const at0942 = (() => { const d = new Date(2026, 11, 15); d.setHours(9, 42, 0, 0); return d.getTime(); })();
type Failure = { code: string; message: string };
let state: FetchState = { paused: false, actor: null, verified: null, updated_at_ms: null };
let failNext: Record<string, Failure | undefined> = {};
const calls: Array<{ command: string; input: Record<string, unknown>; operationId: string | null }> = [];

Object.assign(dom.window, {
  __TAURI_INTERNALS__: {
    transformCallback: () => 1,
    invoke: async (command: string, args: Record<string, unknown>) => {
      if (command !== "sourcebook_invoke") throw new Error(`unexpected command ${command}`);
      const call = { command: args.command as string, input: args.input as Record<string, unknown>, operationId: (args.operationId as string | null) ?? null };
      calls.push(call);
      const failure = failNext[call.command];
      if (failure) { delete failNext[call.command]; throw failure; }
      if (call.command === "sourcebook.fetch.state") return { ...state };
      if (call.command === "sourcebook.fetch.pause") {
        state = { ...state, paused: call.input.paused as boolean, actor: "operator", verified: true, updated_at_ms: at0942 };
        return { paused: state.paused };
      }
      if (call.command === "sourcebook.fetch.live" && state.live_supported) {
        state = { ...state, live_enabled: call.input.enabled as boolean };
        return { enabled: state.live_enabled };
      }
      if (call.command === "sourcebook.seat_day.reject") return { removed: 1, still_from_source: 2, skipped: 3 };
      throw new Error(`unexpected sourcebook command ${call.command}`);
    },
  },
});

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { FETCH_WORDS, FetchPausePanel, fetchStateText, pausedByText } = await import("../src/features/sourcebook/FetchPausePanel.tsx");
const { AGENT_ACTION_ID_PATTERN, SB_IDS } = await import("../src/features/sourcebook/galleryModel.ts");

const desktop = fileURLToPath(new URL("..", import.meta.url));
const of = (command: string) => calls.filter((call) => call.command === command);

beforeEach(() => {
  state = { paused: false, actor: null, verified: null, updated_at_ms: null };
  failNext = {};
  calls.length = 0;
});
afterEach(() => cleanup());

function mount(refreshMs?: number, container?: HTMLElement) {
  const ui = render(createElement(FetchPausePanel, refreshMs === undefined ? {} : { refreshMs }), container ? { container } : undefined);
  const button = () => ui.container.querySelector(`[data-agent-action-id="${SB_IDS.fetchPause}"]`) as HTMLButtonElement;
  const shown = () => ui.getByTestId("sb-fetch-state").textContent;
  return { ui, button, shown };
}

test("the state line says who paused and since when", () => {
  assert.equal(fetchStateText({ paused: false, actor: null, verified: null, updated_at_ms: null }), "Running");
  assert.equal(fetchStateText({ paused: false, actor: "operator", verified: false, updated_at_ms: at0942 }), "Running");
  assert.equal(fetchStateText({ paused: true, actor: "operator", verified: false, updated_at_ms: at0942 }), "Paused by you since 15 Dec 2026, 09:42");
  assert.equal(fetchStateText({ paused: true, actor: "codex.agent-1", verified: false, updated_at_ms: at0942 }), "Paused with the full key as codex.agent-1 since 15 Dec 2026, 09:42");
  assert.equal(fetchStateText({ paused: true, actor: null, verified: null, updated_at_ms: null }), "Paused");
  assert.equal(pausedByText({ actor: "  " }), "by you");
});

test("Pause sends {paused: true} with an operation id, then the line and the button turn; Resume sends false", async () => {
  const { button, shown } = mount();
  assert.equal(button().disabled, true, "nothing to press before the state is read");
  await waitFor(() => assert.equal(shown(), "Running"));
  assert.equal(button().textContent, FETCH_WORDS.pause);
  assert.equal(of("sourcebook.fetch.state")[0].operationId, null, "the read has no operation id");

  fireEvent.click(button());
  await waitFor(() => assert.equal(shown(), "Paused by you since 15 Dec 2026, 09:42"));
  assert.equal(button().textContent, FETCH_WORDS.resume);
  const pause = of("sourcebook.fetch.pause");
  assert.equal(pause.length, 1);
  assert.deepEqual(pause[0].input, { paused: true });
  assert.match(pause[0].operationId ?? "", UUID);
  assert.equal(of("sourcebook.fetch.state").length, 3, "read when shown, read again before the change, read back after it");

  fireEvent.click(button());
  await waitFor(() => assert.equal(shown(), "Running"));
  assert.deepEqual(of("sourcebook.fetch.pause")[1].input, { paused: false });
  assert.notEqual(of("sourcebook.fetch.pause")[1].operationId, pause[0].operationId, "each change is its own operation");
});

test("a refusal shows the backend's sentence and leaves the state as it was", async () => {
  const { ui, button, shown } = mount();
  await waitFor(() => assert.equal(shown(), "Running"));
  failNext["sourcebook.fetch.pause"] = { code: "NOT_PERMITTED", message: "Only the operator pauses Sourcebook fetching." };
  fireEvent.click(button());
  await waitFor(() => assert.equal(ui.getByRole("status").textContent, "Could not change it: Only the operator pauses Sourcebook fetching."));
  assert.equal(shown(), "Running");
  assert.equal(button().textContent, FETCH_WORDS.pause);
  assert.equal(button().disabled, false);
});

test("when the state cannot be read the button stays off and the reason shows", async () => {
  failNext["sourcebook.fetch.state"] = { code: "NOT_READY", message: "Sourcebook is not ready yet." };
  const { ui, button, shown } = mount();
  await waitFor(() => assert.equal(ui.getByRole("status").textContent, "Could not read it: Sourcebook is not ready yet."));
  assert.equal(shown(), "-");
  assert.equal(button().disabled, true);
  assert.equal(of("sourcebook.fetch.pause").length, 0);
});

// Hidden-app proof M09, added step (2026-12-16): a pause set with the full key showed as "Running" until a restart,
// and the shown "Pause fetching" then rewrote it as the operator's.
test("a pause set outside the window shows without a restart, and nothing is read while the page is hidden", async () => {
  const section = document.createElement("section");
  document.body.appendChild(section);
  const { shown, button } = mount(20, section);
  await waitFor(() => assert.equal(shown(), "Running"));

  state = { paused: true, actor: "codex.agent-1", verified: false, updated_at_ms: at0942 };
  await waitFor(() => assert.equal(shown(), "Paused with the full key as codex.agent-1 since 15 Dec 2026, 09:42"));
  assert.equal(button().textContent, FETCH_WORDS.resume);
  assert.equal(of("sourcebook.fetch.pause").length, 0, "reading again changes nothing");

  section.hidden = true; // App.tsx hides every page but the current one this way
  await new Promise((resolve) => setTimeout(resolve, 60));
  const reads = of("sourcebook.fetch.state").length;
  state = { paused: false, actor: "codex.agent-1", verified: false, updated_at_ms: at0942 };
  await new Promise((resolve) => setTimeout(resolve, 120));
  assert.equal(of("sourcebook.fetch.state").length, reads, "a hidden page reads nothing");
  assert.equal(shown(), "Paused with the full key as codex.agent-1 since 15 Dec 2026, 09:42");

  section.hidden = false;
  await waitFor(() => assert.equal(shown(), "Running"));
  section.remove();
});

test("a press after the switch was turned elsewhere shows the true state and changes nothing", async () => {
  const { button, shown } = mount();
  await waitFor(() => assert.equal(shown(), "Running"));
  state = { paused: true, actor: "codex.agent-1", verified: false, updated_at_ms: at0942 };

  fireEvent.click(button());
  await waitFor(() => assert.equal(shown(), "Paused with the full key as codex.agent-1 since 15 Dec 2026, 09:42"));
  assert.equal(of("sourcebook.fetch.pause").length, 0, "the pause somebody else set is not rewritten as the operator's");
  assert.equal(button().textContent, FETCH_WORDS.resume);
  assert.equal(button().disabled, false);
});

test("a later read that fails leaves the shown state", async () => {
  const { ui, shown } = mount(20);
  await waitFor(() => assert.equal(shown(), "Running"));
  const reads = of("sourcebook.fetch.state").length;
  failNext["sourcebook.fetch.state"] = { code: "STORE_REFUSED", message: "The library store did not answer." };
  await waitFor(() => assert.ok(of("sourcebook.fetch.state").length > reads + 1));
  assert.equal(shown(), "Running");
  assert.equal(ui.queryByRole("status"), null);
});

test("installed live access requires a separate operator action and survives a pause", async () => {
  state = { ...state, live_supported: true, live_ready: true, live_enabled: false };
  const { ui, button, shown } = mount();
  await waitFor(() => assert.equal(shown(), "Live access off"));
  const live = ui.getByTestId("sb-fetch-live");
  assert.equal(live.hasAttribute("data-agent-action-id"), false);
  assert.equal(live.textContent, "Enable live access");
  assert.equal(of("sourcebook.fetch.live").length, 0);
  fireEvent.click(live);
  await waitFor(() => assert.equal(shown(), "Running"));
  assert.deepEqual(of("sourcebook.fetch.live")[0].input, { enabled: true });
  assert.match(of("sourcebook.fetch.live")[0].operationId ?? "", UUID);
  assert.equal(of("sourcebook.fetch.pause").length, 0);
  fireEvent.click(button());
  await waitFor(() => assert.match(shown() ?? "", /^Paused by you/));
  assert.equal(live.textContent, "Disable live access");
  fireEvent.click(live);
  await waitFor(() => assert.equal(live.textContent, "Enable live access"));
  assert.equal(state.paused, true);
  assert.deepEqual(of("sourcebook.fetch.live")[1].input, { enabled: false });
  fireEvent.click(button());
  await waitFor(() => assert.equal(shown(), "Live access off"));
  assert.equal(of("sourcebook.fetch.live").length, 2);
});

test("removal is operator-only and uses the selected UTC date", async () => {
  state = { ...state, live_supported: true, live_enabled: false, live_ready: true };
  const { ui } = mount();
  fireEvent.click(await ui.findByText("Remove one day of agent additions"));
  const remove = ui.getByText("Remove from books") as HTMLButtonElement;
  assert.ok(remove.disabled);
  assert.equal(remove.hasAttribute("data-agent-action-id"), false);
  fireEvent.change(ui.getByLabelText("Seat name"), { target: { value: "agent-1" } });
  fireEvent.change(ui.getByLabelText("UTC date"), { target: { value: "2026-04-12" } });
  fireEvent.click(remove);
  await ui.findByText("1 removed from books. 2 kept through other sources. 3 skipped.");
  assert.deepEqual(of("sourcebook.seat_day.reject")[0].input, { seat: "agent-1", day: "20260412" });
});

test("fixture profiles expose only the agent-declared pause control and Options adds no card", async () => {
  const { ui, shown } = mount();
  await waitFor(() => assert.equal(shown(), "Running"));
  assert.equal(ui.getAllByRole("button").length, 1);
  assert.equal(ui.queryByTestId("sb-fetch-live"), null);
  assert.match(SB_IDS.fetchPause, AGENT_ACTION_ID_PATTERN);
  const panel = readFileSync(join(desktop, "src", "features", "sourcebook", "FetchPausePanel.tsx"), "utf8");
  assert.match(panel, /data-agent-action-id=\{SB_IDS\.fetchPause\}\s+data-agent-effect-class="reversible_state_change"/);
  const options = readFileSync(join(desktop, "src", "pages", "OptionsPage.tsx"), "utf8");
  assert.match(options, /<h2 id="options-diagnostics-sourcebook-fetch-heading">Sourcebook fetching<\/h2>\s*<p>\{FETCH_WORDS\.explain\}<\/p>\s*<FetchPausePanel \/>/);
  assert.doesNotMatch(panel, /className="[^"]*card/);
  const css = readFileSync(join(desktop, "src", "features", "sourcebook", "sourcebook.css"), "utf8");
  assert.match(css, /\.sb-fetch-state \{ word-break: normal; overflow-wrap: anywhere; \}/, "the status sentence breaks between words");
  assert.match(panel, /className="v sb-fetch-state"/);
});
