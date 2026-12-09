import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { setupDom } from "./wp0360FakeSourcebook.ts";

// WP-0366 MT-04 layout of the Agent seats section at the hidden 800 x 600 window and at 1280 x 800 (decision options,
// review-1 m15; A27): nothing forces sideways scrolling. jsdom has no layout engine, so the rules are read from agentSeats.css
// and the room is computed with the panel width the contract author measured on the judged mock-up at 800 x 600 (470 px,
// contract observations O6 and O8) and the same frame at 1280 x 800 (the Options nav keeps its 210 px maximum, so the panel
// gains the whole 480 px). The path breaks anywhere, every row of controls wraps, no fact is kept on one line, no width is fixed
// above 520 px and no CSS content holds words.
const dom = setupDom();
const desktop = fileURLToPath(new URL("..", import.meta.url));
const css = readFileSync(join(desktop, "src", "features", "agentSeats", "agentSeats.css"), "utf8");

/** A CSS rule's declarations, by its exact selector. */
function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\>]/g, "\\$&");
  const match = new RegExp(`(^|[\\n}])\\s*${escaped} \\{`).exec(css);
  assert.ok(match, selector);
  const at = match.index + match[0].length;
  return css.slice(at, css.indexOf("}", at));
}

const PANEL = { "800x600": 470, "1280x800": 950 };
// Widths of the pieces that cannot break, at the Options text (about 7.2 px a character, buttons with 22 px of padding and edge).
const button = (words: string) => Math.ceil(words.length * 7.2) + 22;

afterEach(async () => { const { cleanup } = await import("@testing-library/react"); cleanup(); });

test("the seat file path and the seat name break anywhere; the path takes its own line under the facts", () => {
  for (const declaration of [/overflow-wrap: anywhere;/, /flex: 1 1 100%;/, /min-width: 0;/]) assert.match(rule(".as-path"), declaration);
  assert.match(rule(".as-name"), /overflow-wrap: anywhere;/);
  for (const selector of [".as-say", ".as-note"]) assert.match(rule(selector), /overflow-wrap: anywhere;/, selector);
});

test("every row of controls wraps: the seat row, its buttons, the New key question, the make row and the help line", () => {
  for (const selector of [".as-row", ".as-buttons", ".as-confirm", ".as-make", ".as-help"]) {
    assert.match(rule(selector), /display: flex;/, selector);
    assert.match(rule(selector), /flex-wrap: wrap;/, selector);
  }
  assert.match(rule(".as-section"), /min-width: 0;/);
  assert.match(rule(".as-row"), /min-width: 0;/);
});

test("no white-space nowrap, no fixed width above 520 px, no sideways scroller, no positioned layer, no content with words", () => {
  assert.doesNotMatch(css, /white-space\s*:\s*nowrap/);
  assert.doesNotMatch(css, /text-overflow/);
  for (const match of css.matchAll(/(?:^|[;{\s])((?:min-|max-)?width|flex-basis)\s*:\s*([0-9.]+)px/g)) {
    assert.ok(Number(match[2]) <= 520, `${match[1]}: ${match[2]}px`);
  }
  assert.match(rule('.as-make input[type="text"]'), /max-width: 100%;/);
  assert.doesNotMatch(css, /overflow(-x)?\s*:\s*(scroll|auto)/);
  assert.doesNotMatch(css, /position\s*:\s*(absolute|fixed)/);
  assert.doesNotMatch(css, /(^|[;{\s])content\s*:/);
});

test("at 800 x 600 and 1280 x 800 every piece that cannot break fits the panel", async () => {
  const { SEAT_WORDS } = await import("../src/features/agentSeats/agentSeatsApi.ts");
  const input = Number(/width: (\d+)px;/.exec(rule('.as-make input[type="text"]'))![1]);
  const pieces: Record<string, number> = {
    "Make a seat": button(SEAT_WORDS.make_button),
    "Make a new key": button(SEAT_WORDS.new_key_confirm_yes),
    "Keep the old key": button(SEAT_WORDS.new_key_confirm_no),
    "Disable and New key on one line": button(SEAT_WORDS.disable_button) + 6 + button(SEAT_WORDS.new_key_button),
    "the name field": input,
    "the help button": 30,
  };
  for (const [frame, width] of Object.entries(PANEL)) {
    for (const [piece, size] of Object.entries(pieces)) assert.ok(size < width, `${frame}: ${piece} ${size} px of ${width} px`);
  }
});

test("rendered rows keep the mock-up's order: name, state, made, last call, calls, buttons, then the path", async () => {
  Object.assign(dom.window, {
    __TAURI_INTERNALS__: {
      transformCallback: () => 1,
      invoke: async (command: string) => {
        if (command !== "agent_seats_status") throw new Error(`unexpected command ${command}`);
        return {
          record_state: "ok", safe_mode: false, max_seats: 4, max_enabled: 3, next_name: "agent-2",
          seats: [{ seat: "agent-1", enabled: true, created_at_ms: Date.now(), seat_file: "D:\\VoxVulgi_test\\agent_seats\\agent-1.json", last_call_at_ms: null, calls_last_minute: 0 }],
        };
      },
    },
  });
  const { render, waitFor } = await import("@testing-library/react");
  const { AgentSeatsPanel } = await import("../src/features/agentSeats/AgentSeatsPanel.tsx");
  const probe = { port: async () => 4242, fetch: async () => ({ ok: true, json: async () => ({ profile: "surrealdb_installed", agent_headless: false }) }) };
  const ui = render(createElement(AgentSeatsPanel, { probe }));
  const row = await waitFor(() => ui.getByTestId("agent-seats-row.agent-1"));
  assert.deepEqual([...row.children].map((child) => child.className), ["as-name", "as-state", "as-fact", "as-fact", "as-fact", "as-buttons", "as-path"]);
  assert.ok(ui.container.querySelector("[style]") === null);
});
