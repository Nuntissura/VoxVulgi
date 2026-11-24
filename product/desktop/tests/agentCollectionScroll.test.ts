import test from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { buildAgentUiAudit, performAgentUiAction } from "../src/lib/agentUiAudit";

test("audited collection scrolling exposes full count and refuses undeclared targets", () => {
  const dom = new JSDOM('<!doctype html><div role="list" aria-label="All media" data-testid="media" data-agent-scroll-region="true" data-total-count="162414" data-rendered-count="30"></div><button>Other control</button><div role="listitem" aria-posinset="162414" aria-setsize="162414" data-collection-key="last-media"></div>');
  const keys = ["window", "document", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "HTMLSelectElement", "HTMLButtonElement", "HTMLDetailsElement", "getComputedStyle", "CSS"];
  const original = new Map(keys.map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  for (const key of keys) Object.defineProperty(globalThis, key, { configurable: true, value: key === "CSS" ? { escape: (value: string) => value } : key === "getComputedStyle" ? dom.window.getComputedStyle.bind(dom.window) : (dom.window as unknown as Record<string, unknown>)[key] });
  try {
    const list = dom.window.document.querySelector<HTMLElement>('[role="list"]')!;
    for (const element of dom.window.document.body.children) {
      element.getClientRects = () => [{ x: 0, y: 0, width: 500, height: 300 }] as unknown as DOMRectList;
      element.getBoundingClientRect = () => ({ x: 0, y: 0, top: 0, left: 0, bottom: 300, right: 500, width: 500, height: 300 }) as DOMRect;
    }
    Object.defineProperty(list, "scrollHeight", { value: 10_000 });
    Object.defineProperty(list, "clientHeight", { value: 300 });
    const audit = buildAgentUiAudit();
    const row = audit.elements.find((element) => element.test_id === "media")!;
    const button = audit.elements.find((element) => element.tag === "button")!;
    assert.ok(row.safe_actions.includes("scroll_surface"));
    assert.deepEqual(row.scroll, { top: 0, height: 10_000, client_height: 300, total_count: 162414, rendered_count: 30 });
    assert.deepEqual(audit.elements.find((element) => element.role === "listitem")?.collection_position, { position: 162414, total: 162414, item_key: "last-media", collection_label: null });
    assert.throws(() => performAgentUiAction({ audit_id: row.audit_id, action: "scroll_surface", scroll_top: 99999 }), /actor_id/);
    const receipt = performAgentUiAction({ audit_id: row.audit_id, action: "scroll_surface", actor_id: "codex.list-proof", scroll_top: 99999 });
    assert.equal(receipt.scroll_top, 9700);
    assert.throws(() => performAgentUiAction({ audit_id: button.audit_id, action: "scroll_surface", actor_id: "codex.list-proof", scroll_top: 1 }), /undeclared/);
  } finally {
    for (const key of keys) { const descriptor = original.get(key); if (descriptor) Object.defineProperty(globalThis, key, descriptor); else Reflect.deleteProperty(globalThis, key); }
    dom.window.close();
  }
});
