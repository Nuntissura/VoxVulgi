import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom } from "./wp0360FakeSourcebook.ts";
import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

// WP-0361 MT-05 follow-up (decision D-2026-12-04-wp0361-mt05-gaps, 11): on a Sourcebook tab without the gallery
// grid (Subjects, a subject's page) the WebView answers agent-snapshot-settle at once with settled true and reason
// no_gallery, instead of letting the bridge wait its full limit; App.tsx is unchanged.
const dom = setupDom();
const fake = createSubjectsFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { answerSnapshotSettle, galleryGridAbsent, setSourcebookSurface } = await import("../src/features/sourcebook/galleryModel.ts");
const desktop = fileURLToPath(new URL("..", import.meta.url));
afterEach(() => { cleanup(); setSourcebookSurface({ visible: false, tab: "gallery" }); });

type Answer = { requestId: string; settled: boolean; waitedMs: number; reason?: string };
const deps = (answers: Answer[], wait: (ms: number) => Promise<boolean>, current = true) => ({
  current: () => current,
  wait,
  timeoutMs: 3_000,
  answer: async (answer: Answer) => { answers.push(answer); },
});

test("no gallery grid on the shown tab: settled true at once with reason no_gallery, no tile wait, one console line for /agent/dump", async (t) => {
  const logs = t.mock.method(console, "log", () => undefined);
  const answers: Answer[] = [];
  let waited = false;
  const result = await answerSnapshotSettle("req-1", { ...deps(answers, async () => { waited = true; return false; }), noGallery: () => true });
  assert.equal(waited, false, "the tiles are not waited for");
  assert.deepEqual(answers.map((answer) => [answer.requestId, answer.settled, answer.reason]), [["req-1", true, "no_gallery"]]);
  assert.ok(answers[0].waitedMs < 50, `answered after ${answers[0].waitedMs} ms`);
  assert.deepEqual(result, answers[0]);
  assert.equal(logs.mock.callCount(), 1);
  assert.match(String(logs.mock.calls[0].arguments[0]), /^\[Sourcebook\] snapshot settle: no gallery grid on this tab; answered at once \(no_gallery\)$/);

  // The gallery tab still waits for its tiles, and another page still answers at once without a reason.
  const gallery: Answer[] = [];
  await answerSnapshotSettle("req-2", { ...deps(gallery, async () => true), noGallery: () => false });
  assert.deepEqual(gallery.map((answer) => [answer.settled, answer.reason]), [[true, undefined]]);
  const other: Answer[] = [];
  let otherWaited = false;
  await answerSnapshotSettle("req-3", { ...deps(other, async () => { otherWaited = true; return false; }, false), noGallery: () => true });
  assert.equal(otherWaited, false);
  assert.deepEqual(other.map((answer) => [answer.settled, answer.reason]), [[true, undefined]], "no_gallery only on the Sourcebook page");
});

test("by default the answer reads the page's tab: Subjects and a subject's page answer at once; Gallery and a page still loading wait", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  assert.equal(galleryGridAbsent(), false, "nothing mounted: a selected but still loading page is waited for");
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  assert.equal(galleryGridAbsent(), false, "the Gallery tab has its grid");
  let waits = 0;
  const wait = async () => { waits += 1; return true; };
  const answers: Answer[] = [];
  await answerSnapshotSettle("req-4", deps(answers, wait));
  assert.equal(waits, 1, "the gallery's tiles are waited for");
  assert.equal(answers[0].reason, undefined);

  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.equal(galleryGridAbsent(), true));
  await answerSnapshotSettle("req-5", deps(answers, wait));
  assert.equal(waits, 1, "no wait on the Subjects tab");
  assert.deepEqual([answers[1].settled, answers[1].reason], [true, "no_gallery"]);

  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  await waitFor(() => assert.equal(galleryGridAbsent(), false));
  ui.rerender(createElement(SourcebookPage, { visible: false }));
  await waitFor(() => assert.equal(galleryGridAbsent(), false, "another page: the page's own rule applies (current() is false there)"));
  ui.unmount();
  assert.equal(galleryGridAbsent(), false);
});

test("App.tsx is unchanged and its answer keeps passing requestId, settled and waitedMs only (the reason stays in the WebView)", () => {
  const app = readFileSync(join(desktop, "src", "App.tsx"), "utf8");
  assert.match(app, /answer: \(\{ requestId, settled, waitedMs \}\) => invoke\("agent_snapshot_settled", \{ requestId, settled, waitedMs \}\)/);
  const model = readFileSync(join(desktop, "src", "features", "sourcebook", "galleryModel.ts"), "utf8");
  assert.match(model, /const noGallery = current && \(deps\.noGallery \?\? galleryGridAbsent\)\(\);/);
  const page = readFileSync(join(desktop, "src", "features", "sourcebook", "SourcebookPage.tsx"), "utf8");
  assert.match(page, /setSourcebookSurface\(\{ visible, tab \}\);\n\s+return \(\) => setSourcebookSurface\(\{ visible: false, tab \}\);/);
});
