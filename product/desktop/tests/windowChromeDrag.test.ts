import test from "node:test";
import assert from "node:assert/strict";
import { canStartWindowChromeDrag } from "../src/lib/windowChromeDrag";

function closestBoundary(inRegion: boolean, excludedAncestor?: string): Pick<Element, "closest"> {
  const match = {} as Element;
  return {
    closest(selector: string) {
      if (selector === '[data-window-drag-region="true"]') return inRegion ? match : null;
      return excludedAncestor && selector.split(", ").includes(excludedAncestor) ? match : null;
    },
  };
}

test("dark chrome and brand descendants admit only an unhandled primary pointer", () => {
  const chrome = closestBoundary(true);
  assert.equal(canStartWindowChromeDrag(chrome, 0, false), true);
  assert.equal(canStartWindowChromeDrag(chrome, 1, false), false);
  assert.equal(canStartWindowChromeDrag(chrome, 2, false), false);
  assert.equal(canStartWindowChromeDrag(chrome, 0, true), false);
  assert.equal(canStartWindowChromeDrag(closestBoundary(false), 0, false), false);
});

test("interactive descendants and the cream display never initiate native window movement", () => {
  for (const ancestor of ["button", "a", "input", "textarea", "select", "option", "label", "summary", '[role="button"]', '[role="slider"]', '[role="textbox"]', '[contenteditable]:not([contenteditable="false"])', '[data-no-drag="true"]']) {
    assert.equal(canStartWindowChromeDrag(closestBoundary(true, ancestor), 0, false), false, ancestor);
  }
});
