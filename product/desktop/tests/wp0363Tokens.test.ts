import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

// WP-0363 MT-05 colour tokens (decision colour-tokens; interface.tokens; A27): sourcebook.css defines the ten custom properties on
// .sb-page with the contract's hex values; the contrast ratios are computed again from the file with the WCAG relative-luminance
// formula (G18): each mark ink at least 4.5:1 on its background, each dot colour and the ring at least 3:1 on the three chassis
// tones of App.css; the values equal the contract's to 0.01; the grey mark carries its 1 px border, the green and amber marks none.
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const css = read("src", "features", "sourcebook", "sourcebook.css");
const block = css.slice(css.indexOf("/* WP-0363 Colours"));
const app = read("src", "App.css");
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0363_SOURCEBOOK_COLOURS_v1.json"));
const tokens = contract.interface.tokens as { properties: string; contrast: string };

function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\>]/g, "\\$&");
  const match = new RegExp(`(^|[\\n}])\\s*${escaped} \\{`).exec(block);
  assert.ok(match, selector);
  const at = match.index + match[0].length;
  return block.slice(at, block.indexOf("}", at));
}
const props = (text: string) => Object.fromEntries([...text.matchAll(/(--sb-depth-[a-z-]+): (#[0-9a-f]{6})/g)].map((match) => [match[1], match[2]]));
const channel = (value: number) => { const c = value / 255; return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
const luminance = (hex: string) => { const n = Number.parseInt(hex.slice(1), 16); return 0.2126 * channel(n >> 16) + 0.7152 * channel((n >> 8) & 255) + 0.0722 * channel(n & 255); };
const ratio = (a: string, b: string) => { const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const near = (value: number, expected: number, name: string) => assert.ok(Math.abs(value - expected) <= 0.011, `${name}: ${value.toFixed(3)} against ${expected}`);

test("the ten custom properties on .sb-page carry the contract's hex values", () => {
  const defined = props(rule(".sb-page"));
  assert.equal(Object.keys(defined).length, 10);
  assert.deepEqual(defined, props(tokens.properties));
  assert.equal([...block.matchAll(/--sb-depth-[a-z-]+:/g)].length, 10, "no other custom property: the grey border is written in its rule");
});

test("contrast ratios computed from sourcebook.css: marks at least 4.5:1, dots and ring at least 3:1 on the three chassis tones, equal to the contract's", () => {
  const p = props(rule(".sb-page"));
  const chassis = [0, 1, 2].map((index) => new RegExp(`--chassis-${index}: (#[0-9a-f]{6});`).exec(app)![1]);
  assert.deepEqual(chassis, ["#ebeef1", "#d6dbe2", "#b2bac4"]);
  for (const name of ["green", "amber", "grey"]) {
    const value = ratio(p[`--sb-depth-${name}-ink`], p[`--sb-depth-${name}-bg`]);
    assert.ok(value >= 4.5, `${name} mark`);
    near(value, Number(new RegExp(`${name} (\\d+\\.\\d+):1`).exec(tokens.contrast)![1]), `${name} mark`);
  }
  const listed = (name: string) => new RegExp(`${name} (\\d+\\.\\d+), (\\d+\\.\\d+), (\\d+\\.\\d+)`).exec(tokens.contrast)!.slice(1).map(Number);
  for (const [name, property] of [["green", "--sb-depth-green-dot"], ["amber", "--sb-depth-amber-dot"], ["grey", "--sb-depth-grey-dot"], ["ring", "--sb-depth-ring"]]) {
    const values = chassis.map((tone) => ratio(p[property], tone));
    values.forEach((value, index) => { assert.ok(value >= 3, `${name} on ${chassis[index]}`); near(value, listed(name)[index], `${name} on ${chassis[index]}`); });
  }
  near(ratio(p["--sb-depth-grey-bg"], chassis[1]), 1.02, "the grey mark's background against the middle chassis tone");
});

test("the marks take their colours from the tokens; the grey mark carries a 1 px border, the green and amber marks none", () => {
  for (const name of ["green", "amber"]) {
    assert.equal(rule(`.sb-page .sb-dchip-${name}`).trim(), `background: var(--sb-depth-${name}-bg); color: var(--sb-depth-${name}-ink);`);
  }
  assert.equal(rule(".sb-page .sb-dchip-grey").trim(), "background: var(--sb-depth-grey-bg); color: var(--sb-depth-grey-ink); border: 1px solid rgba(47, 58, 71, 0.35);");
  assert.match(rule(".sb-page .sb-dchip"), /border: 0;/);
  assert.match(rule(".sb-dd-green"), /background: var\(--sb-depth-green-dot\);/);
  assert.match(rule(".sb-dd.sb-dd-amber"), /background: var\(--sb-depth-amber-dot\);/);
  assert.match(rule(".sb-dd.sb-dd-grey"), /border: 2px solid var\(--sb-depth-grey-dot\);/);
  assert.match(rule(".sb-dd-oor"), /outline: 1px solid var\(--sb-depth-ring\); outline-offset: 1px;/);
});
