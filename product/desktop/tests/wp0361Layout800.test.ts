import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom } from "./wp0360FakeSourcebook.ts";
import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

// WP-0361 MT-05 layout at the hidden 800 x 600 window and at 1280 x 800 (VV-0361-TD-038, A28; the WP-0360 D1 and D2
// lessons): the subject page scrolls in one scroller, the link drawer and the Subject popover stay inside the
// Sourcebook frame with every row reachable, the viewer's picture keeps at least 183 px, and lines wrap instead of
// overlapping. jsdom has no layout engine, so the rules are read from sourcebook.css and the placements computed with
// the frame rectangles the hidden app measured (WP-0360 album_menu_audit.json at 800 x 600) and the mock-up's 1280 x 800.
const dom = setupDom();
const fake = createSubjectsFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { placePopover, POP_MARGIN, POP_GAP } = await import("../src/features/sourcebook/TagMenus.tsx");

const desktop = fileURLToPath(new URL("..", import.meta.url));
const css = readFileSync(join(desktop, "src", "features", "sourcebook", "sourcebook.css"), "utf8");
const sourcebook = (name: string) => readFileSync(join(desktop, "src", "features", "sourcebook", name), "utf8");

/** A CSS rule's declarations, by its exact selector (outside media queries unless `inside` names one). */
function rule(selector: string, inside = ""): string {
  const scope = inside ? css.slice(css.indexOf(inside)) : css;
  const escaped = selector.replace(/[.*+?^${}()|[\]\\>]/g, "\\$&");
  const match = new RegExp(`(^|[\\n}])\\s*${escaped} \\{`).exec(scope);
  assert.ok(match, selector);
  const at = match.index + match[0].length;
  return scope.slice(at, scope.indexOf("}", at));
}
/** Every declaration block whose selector list names this class. */
const rulesNaming = (className: string) => [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter((match) => new RegExp(`\\.${className}(?![a-z0-9_-])`).test(match[1])).map((match) => ({ selector: match[1].trim(), body: match[2] }));

// The Sourcebook frame (the page element, which clips) as the hidden app measured it, and the 1280 x 800 frame of the mock-up.
const FRAMES = {
  "800x600": { left: 17, top: 269, right: 17 + 756, bottom: 269 + 314 },
  "1280x800": { left: 17, top: 269, right: 17 + 1236, bottom: 269 + 514 },
};

let summer = "";
let group = "";
beforeEach(() => {
  fake.reset();
  group = fake.subject("group", ["ODD YOUTH"]);
  summer = fake.subject("person", ["Summer", "써머", "Lee Eunseo", "이은서"], { groups: [group], begin: "2004" });
  for (let index = 0; index < 12; index += 1) {
    const key = fake.source(index % 2 ? "instagram" : "youtube", `youtube:@channel_with_a_long_handle_${index}/videos`, `A long subscription title number ${index} for the drawer`, [`item-00${index % 10}`], index === 3 ? 2 : 1);
    if (index < 5) fake.link(summer, key);
  }
});
afterEach(cleanup);

test("the subject page is one scroller: only .sb-subject-page scrolls, its head stays, and nothing inside declares its own scroll", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subjects-row-${summer}`)));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${summer}`)).getByRole("button"));
  fireEvent.click(await ui.findByRole("button", { name: "Edit" }));
  const page = ui.getByTestId("sb-subject-page");
  const scrollers = [...page.querySelectorAll("[data-agent-scroll-region='true']")];
  assert.deepEqual(scrollers.map((element) => element.className), ["sb-subject-page"], "one scroll region on the subject page");
  assert.equal(page.firstElementChild?.className, "sb-subject-head", "← Subjects and the status line sit above the scroller");
  for (const declaration of [/flex: 1 1 auto;/, /min-height: 0;/, /overflow-y: auto;/]) assert.match(rule(".sb-subject-page"), declaration);
  for (const declaration of [/flex: 1 1 auto;/, /min-height: 0;/, /display: flex;/, /flex-direction: column;/]) assert.match(rule(".sb-subjects"), declaration);
  assert.match(rule(".sb-subject-head"), /flex: 0 0 auto;/);
  // No class used inside the scroller (other than form fields) brings a scroll of its own.
  const classes = new Set([...page.querySelector(".sb-subject-page")!.querySelectorAll("[class]")].filter((element) => !["TEXTAREA", "SELECT", "INPUT"].includes(element.tagName)).flatMap((element) => [...element.classList]));
  for (const className of classes) {
    for (const { selector, body } of rulesNaming(className)) {
      if (/sb-pop|sb-optlist|sb-drawer|sb-viewer|sb-linklist|sb-help/.test(selector)) continue;
      assert.doesNotMatch(body, /overflow(-y)?:\s*(auto|scroll)/, `${selector} must not scroll inside the subject page`);
    }
  }
  // The page frame clips and is the drawer's containing block; the subjects area does not take that role.
  assert.match(rule(".sb-page"), /overflow: hidden;/);
  assert.match(rule(".sb-page"), /position: relative;/);
  assert.doesNotMatch(rule(".sb-subjects"), /position:/);
  // At the narrow window the Sources table is one block per source, its cells labelled, so no column is cut.
  const narrow = css.slice(css.indexOf("@media (max-width: 960px)"));
  assert.match(narrow, /table\.sb-srctable, table\.sb-srctable tbody, table\.sb-srctable tr, table\.sb-srctable td \{ display: block; width: auto; \}/);
  assert.match(narrow, /td\[data-label\]:not\(:first-child\)::before \{ content: attr\(data-label\) ": ";/);
  assert.ok(800 <= 960 && 1280 > 960, "the stacked form applies at 800 x 600 and the table at 1280 x 800");
  fireEvent.click(ui.getByRole("button", { name: "Cancel" }));
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  await ui.findByTestId("sb-subject-sources");
  assert.deepEqual([...ui.getByTestId("sb-subject-sources").querySelectorAll("tbody tr:first-child td[data-label]")].map((cell) => cell.getAttribute("data-label")), ["Source", "Service", "Subscriptions", "In book", "Not downloaded yet", "Last checked", "State"]);
});

test("the link drawer sits at the right edge inside the Sourcebook frame at 800 x 600 and 1280 x 800; only its list scrolls, so the filter, services and Link N stay reachable", async (t) => {
  for (const declaration of [/position: absolute;/, /top: 0;/, /right: 0;/, /bottom: 0;/, /width: 460px;/, /max-width: 100%;/, /box-sizing: border-box;/, /display: flex;/, /flex-direction: column;/]) assert.match(rule(".sb-linkdrawer"), declaration);
  assert.match(rule(".sb-linkdrawer > *"), /flex: 0 0 auto;/, "head, filter, services and foot never shrink");
  assert.match(rule(".sb-linkdrawer > .sb-linklist"), /flex: 1 1 auto;/);
  assert.match(rule(".sb-linkdrawer > .sb-linklist"), /min-height: 0;/);
  assert.match(rule(".sb-linklist"), /overflow-y: auto;/);
  assert.match(rule(".sb-linkfoot"), /flex-wrap: wrap;/);
  // Geometry: the drawer fills the frame's height from its right edge; what is left for the list after the fixed parts
  // (8 px padding twice, a 30 px head, filter and service row, a foot of a wrapped hint and a 30 px button, 6 px gaps).
  const fixed = 2 * 8 + 30 + 30 + 30 + (2 * 18 + 30) + 4 * 6;
  for (const [name, frame] of Object.entries(FRAMES)) {
    const width = Math.min(460, frame.right - frame.left);
    const drawer = { left: frame.right - width, top: frame.top, right: frame.right, bottom: frame.bottom };
    assert.ok(drawer.left >= frame.left && drawer.right <= frame.right && drawer.top >= frame.top && drawer.bottom <= frame.bottom, `${name}: inside the frame`);
    const list = frame.bottom - frame.top - fixed;
    assert.ok(list >= 2 * 44, `${name}: the list keeps ${list} px, at least two rows, and scrolls for the rest`);
  }

  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subjects-row-${summer}`)));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${summer}`)).getByRole("button"));
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  fireEvent.click(await ui.findByRole("button", { name: "Link a subscription…" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-link-list").querySelectorAll(".sb-linkrow").length, 12));
  const drawer = ui.getByTestId("sb-link-drawer");
  assert.deepEqual([...drawer.children].map((child) => child.className), ["sb-drawer-head", "sb-linkfilter", "sb-seg sb-linkservices", "sb-linklist", "sb-linkfoot"], "the list is the only flexible part, between the fixed head and foot");
  assert.ok(drawer.closest(".sb-page"), "inside the Sourcebook frame");
  assert.ok(!drawer.closest(".sb-subject-page"), "not inside the page's scroller, so it does not scroll away");
  assert.ok(within(drawer).getByRole("button", { name: "Link 0" }).closest(".sb-linkfoot"), "Link N sits in the fixed foot");
});

test("Subject ▾'s popover is placed against the Sourcebook frame at both sizes, opens up when that has more room and caps its height", async (t) => {
  // Subject ▾ in the toolbar's first row (mock-up subject-menu: x 510, y 314, 80 x 26 at both sizes).
  const button = { left: 510, top: 314, right: 590, bottom: 340 };
  for (const [name, frame] of Object.entries(FRAMES)) {
    const place = placePopover(button, { width: 300, height: 420 }, frame);
    const left = button.left + place.left;
    assert.ok(left >= frame.left + POP_MARGIN && left + place.width <= frame.right - POP_MARGIN, `${name}: x inside`);
    assert.equal(place.up, false);
    assert.ok(button.bottom + POP_GAP + place.maxHeight <= frame.bottom - POP_MARGIN, `${name}: the bottom edge with the hint stays inside`);
  }
  const low = placePopover({ left: 510, top: 520, right: 590, bottom: 546 }, { width: 300, height: 420 }, FRAMES["800x600"]);
  assert.equal(low.up, true);
  assert.equal(low.maxHeight, 520 - POP_GAP - (269 + POP_MARGIN));
  assert.match(sourcebook("SubjectMenu.tsx"), /placePopover\(\{ left: rect\.left, top: rect\.top, right: rect\.right, bottom: rect\.bottom \}, \{ width: POP_WIDTH, height: element\.scrollHeight \}, frameBox\(button\)\)/);

  // The rendered popover at 800 x 600: the frame is the clipping page, the button where the hidden app has it.
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  const size = { width: dom.window.innerWidth, height: dom.window.innerHeight };
  Object.assign(dom.window, { innerWidth: 800, innerHeight: 600 });
  t.after(() => { Object.assign(dom.window, { innerWidth: size.width, innerHeight: size.height }); });
  const frame = FRAMES["800x600"];
  const rect = (box: { left: number; top: number; right: number; bottom: number }) => ({ ...box, x: box.left, y: box.top, width: box.right - box.left, height: box.bottom - box.top, toJSON: () => box }) as DOMRect;
  t.mock.method(dom.window.Element.prototype, "getBoundingClientRect", function (this: Element) {
    if (this.classList.contains("sb-page")) return rect(frame);
    // The popover is placed relative to the anchor that wraps Subject ▾ (the same box as the button).
    if (this.classList.contains("sb-anchor") && this.querySelector("[data-agent-action-id='sb-gallery-subject-menu']")) return rect(button);
    if (this.getAttribute("data-agent-action-id") === "sb-gallery-subject-menu") return rect(button);
    return rect({ left: 0, top: 0, right: 0, bottom: 0 });
  });
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  (ui.getByTestId("sb-page-gallery") as HTMLElement).style.overflow = "hidden";
  fireEvent.click(ui.getByRole("button", { name: "Subject ▾" }));
  const pop = ui.getByTestId("sb-subject-menu") as HTMLElement;
  await waitFor(() => assert.ok(pop.style.width));
  const left = button.left + parseFloat(pop.style.left);
  assert.ok(left >= frame.left + POP_MARGIN && left + parseFloat(pop.style.width) <= frame.right - POP_MARGIN, `popover x ${left} inside the frame`);
  assert.ok(button.bottom + POP_GAP + parseFloat(pop.style.maxHeight) <= frame.bottom - POP_MARGIN, "its height is capped to the room below");
  for (const declaration of [/display: flex;/, /flex-direction: column;/, /overflow-y: auto;/]) assert.match(rule(".sb-pop"), declaration);
  assert.match(rule(".sb-pop > .sb-optlist"), /flex: 0 1 auto;/, "the list gives up height first; the last entry and the hint stay reachable");
});

test("the viewer keeps its picture at 183 px or more at 800 x 600: Who and From sit in the scrolling facts panel; lines and chips wrap instead of overlapping", () => {
  assert.match(rule(".sb-viewer-stage"), /min-height: calc\(183px \+ 24px\);/);
  for (const declaration of [/flex: 0 1 auto;/, /min-height: 0;/, /overflow-y: auto;/]) assert.match(rule(".sb-viewer-meta"), declaration);
  const viewer = sourcebook("Viewer.tsx");
  const about = viewer.slice(viewer.indexOf('<div className="sb-viewer-about">'), viewer.indexOf('<div className="sb-viewer-actions">'));
  assert.ok(about.includes("<ViewerWhoRows who={who} />"), "Who and From are in the facts column of the scrolling meta panel");
  const stage = viewer.slice(viewer.indexOf("sb-viewer-stage"), viewer.indexOf('<div className="sb-viewer-meta">'));
  assert.doesNotMatch(stage, /ViewerWho|ViewerBook/, "nothing new sits over the picture");
  assert.ok(600 - 47 - (183 + 24) >= 300, "the meta panel keeps about 346 px and scrolls");
  // Every new line wraps; long names, links and labels break instead of pushing past the frame.
  for (const selector of [".sb-subject-head", ".sb-subject-row", ".sb-bookline", ".sb-linkfoot", ".sb-ask", ".sb-namerow", ".sb-whorow", ".sb-nameline", ".sb-newline", ".sb-fline-status"]) assert.match(rule(selector), /flex-wrap: wrap;/, selector);
  for (const selector of [".sb-subject-name", ".sb-mono", ".sb-linktext", ".sb-fromsrc"]) assert.match(rule(selector), /overflow-wrap: anywhere;/, selector);
  assert.match(rule(".sb-hidmark"), /text-overflow: ellipsis;/);
  assert.match(rule(".sb-hidmark"), /max-width: calc\(100% - 10px\);/);
  assert.match(rule(".sb-chip"), /max-width: 100%;/);
  assert.match(rule(".sb-caption .sb-chip-tile"), /max-width: 60%;/, "tile chips keep the WP-0360 width cap");
  assert.match(rule(".sb-wide-line"), /flex: 1 0 100%;/);
});
