import assert from "node:assert/strict";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { LABEL, JOB_ROOT, createAdoptFake, sampleReport } from "./wp0365FakeAdopt.ts";

// WP-0365 MT-05 report and words (VV-0365-POLICY-005, 006, 009, 017, 020, 022, 024, 042 g; TD-010, TD-048): the report as a
// table and lines with "Show names" disclosures of at most 200 names, the fixed date-basis phrases, the byte, time and day
// words without a locale formatter, the counts of the batch line and the result of a finished run.
const dom = setupDom();
installTauri(dom, createAdoptFake() as unknown as Fake);
const { cleanup, fireEvent, render, within } = await import("@testing-library/react");
const { AdoptReportView, approveCountsText, listText, picturesLine } = await import("../src/features/sourcebook/BroughtInTab.tsx");
const words = await import("../src/features/sourcebook/adoptApi.ts");
afterEach(cleanup);

type Report = Parameters<typeof AdoptReportView>[0]["report"];
const report = (variant: "same" | "other" | "rerun" | "listed" = "same") => sampleReport(variant) as unknown as Report;

test("the report: the job line, Pictures in the order of the rule, Disk, one table row per folder with a total, Lists with the unreadable line", () => {
  const ui = render(createElement(AdoptReportView, { report: report(), unlisted: false }));
  const root = ui.getByTestId("sb-adopt-report");
  assert.deepEqual([root.getAttribute("role"), root.getAttribute("aria-label"), root.getAttribute("data-agent-scroll-region")], ["region", "Report", "true"]);
  assert.equal(root.querySelector(".sb-rjob")?.textContent, `${LABEL} scrape job lists v1 · read ${JOB_ROOT}`, "the task id is the label here, so it is not repeated");
  assert.equal(ui.getByTestId("sb-adopt-pictures").textContent,
    "Pictures5,303 in total· 5,303 distinct· 5,298 listed with the same scrape id· 0 already in VoxVulgi· 0 removed earlier, not brought back· 0 already in the store· 5,301 to register· 543 your rejects arrive hidden· 655 small");
  assert.equal(within(ui.getByTestId("sb-adopt-pictures")).getByText(/5,301 to register/).closest(".sb-strong") !== null, true, "to register is bold");
  assert.equal(ui.getByTestId("sb-adopt-disk").textContent, "DiskOne disk (D:): pictures come in as hard links and use no extra space.");
  const table = ui.getByTestId("sb-adopt-folders");
  assert.deepEqual([...table.querySelectorAll("thead th")].map((th) => th.textContent), ["Folder", "Files", "Pictures", "Bytes", "Not pictures", "Subfolders not read"]);
  assert.deepEqual([...table.querySelectorAll("tbody tr")].map((row) => [...row.querySelectorAll("td")].map((cell) => cell.textContent)), [
    ["Keptintake/accepted", "4,105", "4,105", "2.78 GB", "0", "1"],
    ["Your rejectsintake/accepted/operator_rejects", "544", "543", "540 MB", "1", "0"],
    ["Smallintake/supplemental_sub1080_unique_images", "656", "655", "205 MB", "1", "3"],
    ["Total", "5,305", "5,303", "3.52 GB", "2", "4"],
  ]);
  assert.equal(ui.getByTestId("sb-adopt-lists").textContent, "Listsmedia items 5,302 rows, 0 unreadable· small pictures 655 rows, 1 unreadable (line 97)· roster 21 accounts");
  assert.equal(ui.container.querySelector("table")?.closest(".sb-report"), root, "the table scrolls with the report");
  assert.equal(ui.container.querySelectorAll("[class*='card']").length, 0);
});

test("the problem lines: counts, Show names opens at most the answered names with their list and line or their folder (sb-adopt-show-names.<list>)", () => {
  const ui = render(createElement(AdoptReportView, { report: report(), unlisted: false }));
  const line = (list: string) => ui.getByTestId(`sb-adopt-problem-${list}`);
  const summary = (list: string) => line(list).querySelector("summary")!;
  assert.deepEqual(["listed_other_hash", "not_listed", "listed_missing", "not_pictures"].map((list) => summary(list).getAttribute("data-agent-action-id")),
    ["sb-adopt-show-names.listed_other_hash", "sb-adopt-show-names.not_listed", "sb-adopt-show-names.listed_missing", "sb-adopt-show-names.not_pictures"]);
  assert.equal(summary("listed_other_hash").textContent, "Listed with another hash3Show names");
  assert.equal(summary("listed_missing").textContent, "Listed, file missingkept 1 · your rejects 0 · small 1Show names");
  assert.equal(summary("not_pictures").textContent, "Not pictures2Show names");
  assert.equal(line("not_listed").querySelector("ul"), null, "closed until asked");
  fireEvent.click(summary("listed_other_hash"));
  assert.equal(summary("listed_other_hash").getAttribute("aria-expanded"), "true");
  assert.deepEqual([...line("listed_other_hash").querySelectorAll("li")].map((li) => li.textContent), [
    `${LABEL}.b0001.i0000412.s3a91c0de.jpg media items line 412`, `${LABEL}.b0001.i0001877.s0be22f14.jpg media items line 1,877`, `${LABEL}.b0003.i0004410.s9d0e7a21.webp media items line 4,410`,
  ]);
  fireEvent.click(summary("not_listed"));
  assert.deepEqual([...line("not_listed").querySelectorAll("li")].map((li) => li.textContent), ["IMG_0042.jpg (kept)", "screenshot_0117.png (small)"], "as the mock-up");
  fireEvent.click(summary("listed_missing"));
  assert.deepEqual([...line("listed_missing").querySelectorAll("li")].map((li) => li.textContent), [`${LABEL}.b0002.i0002301.s51f0aa9c.jpg media items line 2,301`, "sub1080_0311.webp small pictures line 311"]);
  fireEvent.click(summary("not_pictures"));
  assert.deepEqual([...line("not_pictures").querySelectorAll("li")].map((li) => li.textContent), [".gitkeep (your rejects)", ".gitkeep (small)"]);
  fireEvent.click(summary("listed_other_hash"));
  assert.equal(line("listed_other_hash").querySelector("ul"), null);
  // No names, no disclosure: the line keeps its count.
  const none = render(createElement(AdoptReportView, { report: report("listed"), unlisted: false }));
  const plain = within(none.container).getByTestId("sb-adopt-problem-not_listed");
  assert.equal(plain.tagName, "DIV");
  assert.equal(plain.textContent, "Not in any list0");
});

test("dates by the fixed basis words, bytes, the estimate, the scrape-id hint pointing at Upkeep's Run now (no new label), the accounts", () => {
  const ui = render(createElement(AdoptReportView, { report: report(), unlisted: false }));
  assert.equal(ui.getByTestId("sb-adopt-dates").textContent, "Date from the old listevent date 655 · event date token 0 · event label 12 · event id 1,402 · seed name 2,404 · file name 188 · no date 640");
  const text = ui.getByTestId("sb-adopt-report").textContent ?? "";
  assert.ok(text.includes("Bytes3.52 GB in total · to link 3.52 GB, to copy 0"));
  assert.ok(text.includes("Estimateabout 1 h 46 min (5,301 × 1.2 s, an estimate)"));
  assert.ok(text.includes("Same picture twice0 (a picture in two folders becomes one item; your rejects wins Hidden)"));
  assert.ok(text.includes("Accounts named in the old job21 (out of reach in this version)"));
  const hint = ui.getByTestId("sb-adopt-scrape-hint");
  assert.equal(hint.textContent, "Library pictures without a scrape id1,240first give them their scrape id with Run now on the Upkeep line in Options > Diagnostics > Sourcebook safety copy, so pictures you already have are found");
  assert.equal(within(hint).queryByRole("button"), null, "VV-0365-POLICY-042 d: no new label or button");
  assert.ok(!text.includes("Give pictures a scrape id"));
  const other = within(render(createElement(AdoptReportView, { report: report("other"), unlisted: false })).container);
  assert.equal(other.getByTestId("sb-adopt-disk").textContent, "DiskNot on one disk: the job is on D:, the Sourcebook data folder on C:.");
  assert.ok((other.getByTestId("sb-adopt-report").textContent ?? "").includes("Bytes3.52 GB in total · to copy 3.52 GB"));
  const rerun = within(render(createElement(AdoptReportView, { report: report("rerun"), unlisted: false })).container);
  assert.equal(rerun.getByTestId("sb-adopt-nothing-new").textContent, "Nothing new: all 5,303 pictures of this job are already in VoxVulgi; bringing it in again adds nothing.");
  const ticked = within(render(createElement(AdoptReportView, { report: report("rerun"), unlisted: true })).container);
  assert.equal(ticked.queryByTestId("sb-adopt-nothing-new"), null, "with the tick the two files would come in, so something is new");
});

test("report helpers: the Pictures parts, changed since brought in, list lines, the counts beside the button", () => {
  const base = report();
  assert.equal(picturesLine({ ...base, changed_since_brought_in: 2 }).at(-1), "2 changed since brought in");
  assert.equal(picturesLine(base).length, 9);
  assert.equal(listText("media items", { rows: 5302, unreadable_lines: 3 }), "media items 5,302 rows, 3 unreadable");
  assert.equal(listText("small pictures", { rows: 9, unreadable_lines: [4, 7] }), "small pictures 9 rows, 2 unreadable (lines 4, 7)");
  assert.equal(listText("small pictures", { rows: 9, unreadable_lines: [1, 2, 3, 4, 5, 6] }), "small pictures 9 rows, 6 unreadable (lines 1, 2, 3, 4, 5, …)");
  assert.equal(approveCountsText(base, false), "4,104 kept · 543 your rejects arrive hidden · 654 small · hard links on D:");
  assert.equal(approveCountsText(report("other"), true), "4,105 kept · 543 your rejects arrive hidden · 655 small · copied onto C:");
  const cut = { ...base, pictures: { ...base.pictures, not_listed: 250 } };
  assert.equal(approveCountsText(cut, true), "4,104 kept · 543 your rejects arrive hidden · 654 small · 250 files no list names · hard links on D:", "more files than the 200 sample names: counted apart");
  assert.equal(approveCountsText(report("rerun"), false), "0 to register · 5,303 already in VoxVulgi · a second bring-in adds nothing");
});

test("the six date-basis phrases word for word (VV-0365-POLICY-042 g) and days without a locale formatter", () => {
  assert.deepEqual(["event_date", "event_date_token", "label", "event_id", "seed", "file_name"].map(words.basisPhrase), [
    "(from the event date)", "(from the event date token)", "(from the event label)", "(from the event id)", "(from the seed name)", "(from the file name)",
  ]);
  assert.equal(words.basisPhrase(null), "");
  assert.equal(words.basisPhrase("other"), "");
  assert.equal(words.claimDayText(20260404), "4 Apr 2026");
  assert.equal(words.claimDayText(20260404, true), "Sat 4 Apr 2026");
  assert.equal(words.claimDayText(20260403, true), "Fri 3 Apr 2026");
  assert.equal(words.claimDayText(20260329, true), "Sun 29 Mar 2026");
  assert.equal(words.claimDayText(20040229), "29 Feb 2004");
  for (const bad of [0, 20261340, 20030229, 2026040, -1, Number.NaN]) assert.equal(words.claimDayText(bad), "", String(bad));
});

test("bytes, minutes, the progress and result sentences, the batch line words", () => {
  assert.deepEqual([0, 1, 512, 12_400, 540_000_000, 2_776_000_000, 3_521_000_000].map(words.bytesText), ["0", "1 byte", "512 bytes", "12 KB", "540 MB", "2.78 GB", "3.52 GB"]);
  assert.deepEqual([0, 29_000, 60_000, 3_479_300, 6_361_200].map(words.minutesText), ["under a minute", "under a minute", "1 min", "58 min", "1 h 46 min"]);
  assert.equal(words.checkingText(null), "Checking pictures…");
  assert.equal(words.checkingText({ phase: "hash", done: 1240, total: 5303, per_item_ms: null }), "Checking 1,240 of 5,303 pictures…");
  assert.equal(words.bringingText({ phase: "chunk", done: 2140, total: 5303, per_item_ms: 1100 }), "Bringing in 2,140 of 5,303 · 1.1 s each · about 58 min left");
  assert.equal(words.bringingText({ phase: "start", done: 0, total: 5303, per_item_ms: null }), "Bringing in 0 of 5,303");
  assert.equal(words.broughtInText({ captures_written: 5303, hidden_set: 543 }), "Brought in 4,760 pictures and 543 of your rejects (hidden) from");
  assert.equal(words.broughtInText({ captures_written: 1, hidden_set: 0 }), "Brought in 1 picture and 0 of your rejects (hidden) from");
  const batch = { state: "done" as const, run_id: null, planned: 5303, failed: 2, counts: { kept: 4105, rejects_hidden: 543, small: 655, known_before: 7, total: 5303 } };
  assert.equal(words.batchCountsText(batch), "kept 4,105 · your rejects hidden 543 · small 655 · known before 7 · failed 2");
  assert.equal(words.batchStateText(batch), "Done");
  assert.equal(words.batchStateText({ ...batch, state: "running", run_id: "r" }), "Running");
  assert.equal(words.batchStateText({ ...batch, state: "running", run_id: null, counts: { ...batch.counts, total: 2140 } }), "Stopped at 2,140 of 5,303");
  assert.equal(words.batchStateText({ ...batch, state: "stopped", counts: { ...batch.counts, total: 2140 } }), "Stopped at 2,140 of 5,303");
  assert.equal(words.startButtonText(1), "Bring in 1 picture");
  assert.equal(words.unlistedTickText(1), "Also bring in 1 file no list names");
  assert.equal(words.copyTickText(3_520_000_000, "C:"), "Copy instead (3.52 GB onto C:)");
  assert.deepEqual([words.diskOf(JOB_ROOT), words.diskOf("\\\\?\\d:\\x"), words.diskText("C:\\"), words.diskText("")], ["D:", "D:", "C:", "its disk"]);
  assert.equal(words.startCount(report(), false), 5301);
  assert.equal(words.startCount(report(), true), 5303);
});

test("sample words: the list row, else the folder", () => {
  assert.equal(words.sampleRowText({ line: 412, list: "media_items" }), "media items line 412");
  assert.equal(words.sampleRowText({ line: 1311, list: "sub1080" }), "small pictures line 1,311");
  assert.equal(words.sampleRowText({ line: 7, list: null }), "line 7");
  assert.equal(words.sampleRowText({ line: null, list: null }), "");
  assert.deepEqual((["kept", "rejects", "small", null] as const).map(words.sampleLaneText), ["(kept)", "(your rejects)", "(small)", ""]);
});

test("the preview's run report is {report}; a bare report is read too; progress keeps only its fields", () => {
  const sample = report();
  assert.equal(words.previewReportOf({ report: sample }), sample);
  assert.equal(words.previewReportOf(sample), sample);
  assert.equal(words.previewReportOf({ report: { nope: 1 } }), null);
  assert.equal(words.previewReportOf(null), null);
  assert.deepEqual(words.adoptProgressOf({ phase: "chunk", done: 3, total: 9, per_item_ms: 1100 }), { phase: "chunk", done: 3, total: 9, per_item_ms: 1100 });
  assert.deepEqual(words.adoptProgressOf({ done: 3, total: 9 }), { phase: "", done: 3, total: 9, per_item_ms: null });
  assert.equal(words.adoptProgressOf(null), null);
});
