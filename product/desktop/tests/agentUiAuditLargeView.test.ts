import test from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { buildAgentUiAudit, wellFormedPayload } from "../src/lib/agentUiAudit";

// K15: the YouTube subscriptions view with hundreds of subscriptions. A title shortened in the
// middle of an emoji left half a character; the bridge's JSON reader refuses that (HTTP 502).
const AWKWARD = [
  (index: number) => `${"Ä".repeat(179)}😀 channel ${index}`,
  (index: number) => `${"x".repeat(239)}🎬 clips ${index}`,
  (index: number) => `"Quoted" \\ back\\slash </script> ${index}`,
  (index: number) => `tab\tnew\nline \u0001 control ${index}`,
  (index: number) => `עברית RTL ‏mark ${index} 🇧🇪 flag`,
  (index: number) => `é combining 👩‍👩‍👧 family ${index}`,
];

function allTextsWellFormed(value: unknown): boolean {
  if (typeof value === "string") return !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(value);
  if (Array.isArray(value)) return value.every(allTextsWellFormed);
  if (value && typeof value === "object") return Object.entries(value).every(([key, item]) => allTextsWellFormed(key) && allTextsWellFormed(item));
  return true;
}

test("an audit of 500 subscriptions with awkward titles is JSON the bridge accepts", () => {
  const rows = Array.from({ length: 500 }, (_, index) => {
    const title = AWKWARD[index % AWKWARD.length](index);
    const escaped = title.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;");
    return `<section aria-label="${escaped}"><h3>${escaped}</h3><button aria-label="Stop ${escaped}" data-agent-action-id="subscriptions.stop" data-agent-effect-class="reversible_state_change">Stop</button></section>`;
  }).join("");
  const dom = new JSDOM(`<!doctype html><div class="content"><form aria-label="Add subscription"><input aria-label="Source URL"></form>${rows}</div>`);
  const keys = ["window", "document", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "HTMLSelectElement", "HTMLButtonElement", "HTMLDetailsElement", "getComputedStyle", "CSS"];
  const original = new Map(keys.map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  for (const key of keys) Object.defineProperty(globalThis, key, { configurable: true, value: key === "CSS" ? { escape: (value: string) => value } : key === "getComputedStyle" ? dom.window.getComputedStyle.bind(dom.window) : (dom.window as unknown as Record<string, unknown>)[key] });
  try {
    let top = 0;
    for (const element of dom.window.document.querySelectorAll<HTMLElement>("*")) {
      const y = top; top += 40;
      element.getClientRects = () => [{ x: 0, y, width: 500, height: 40 }] as unknown as DOMRectList;
      element.getBoundingClientRect = () => ({ x: 0, y, top: y, left: 0, bottom: y + 40, right: 500, width: 500, height: 40 }) as DOMRect;
    }
    for (const request of [{ limit: 1500, include_offscreen: true }, { limit: 700, include_offscreen: false }]) {
      const audit = buildAgentUiAudit(request);
      assert.ok(audit.returned_elements > (request.include_offscreen ? 1400 : 0), `${audit.returned_elements}`);
      const response = { ok: true, request_id: "ui-1", operation: "audit", elapsed_ms: 1, result: audit };
      // What the window sends to the bridge, read back: no text may hold half a character.
      assert.ok(allTextsWellFormed(JSON.parse(JSON.stringify(response))), "the audit itself cuts no character in half");
      assert.ok(allTextsWellFormed(JSON.parse(JSON.stringify(wellFormedPayload(response)))));
    }
    assert.equal(wellFormedPayload({ t: "a\uD83D" }).t, "a�");
  } finally {
    for (const key of keys) { const descriptor = original.get(key); if (descriptor) Object.defineProperty(globalThis, key, descriptor); else Reflect.deleteProperty(globalThis, key); }
    dom.window.close();
  }
});
