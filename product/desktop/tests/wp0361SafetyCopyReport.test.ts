import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { setupDom } from "./wp0360FakeSourcebook.ts";

// WP-0361 MT-05 follow-up (decision D-2026-12-04-wp0361-mt05-gaps, 8; VV-0361-POLICY-034, decision restore): the restore
// report shows the eight subject kinds as the rows Subjects, Members and sources and Books, subject notes as their own
// row, and how subjects were found (subjects_mapped_by), book items not found and lines of a later version.
setupDom();
const { cleanup, render, within } = await import("@testing-library/react");
const { ReportTable, SUBJECT_REPORT_GROUPS, SUBJECT_NOTES_KIND, reportRows, subjectsSummaryText } = await import("../src/features/sourcebook/SafetyCopyPanel.tsx");
const desktop = fileURLToPath(new URL("..", import.meta.url));
const contract = JSON.parse(readFileSync(join(desktop, "..", "..", "governance", "workflow", "work_packets", "WP-0361_SOURCEBOOK_SUBJECTS_v1.json"), "utf8"));
afterEach(cleanup);

const counts = (in_copy: number, restored = 0, already = 0, kept = 0, not_matched = 0) => ({ in_copy, restored, already, kept, not_matched });
function report(extra: Record<string, unknown> = {}) {
  return {
    dry_run: true,
    source: { segments: 1, bytes: 900, lines: 300, last_good_seq: 300, head_sha: "ab".repeat(32), damage: null, torn_tail: false, bound_store_id: null, lines_per_kind: { "note.text": 10, "subject.names": 4, "book.member": 50 } },
    per_kind: {
      "note.text": counts(10, 9, 1), "item.hidden_everywhere": counts(3, 3), "item.hash": counts(0), "item.removed": counts(0),
      "tag.name": counts(5, 5), "tag.link": counts(20, 18, 2),
      "subject.names": counts(4, 2, 1, 1), "subject.info": counts(4, 2, 2), "subject.state": counts(5, 3, 2),
      "subject.member": counts(6, 6), "source.def": counts(7, 5, 2), "source.link": counts(8, 6, 1, 0, 1),
      "book.member": counts(50, 40, 5, 2, 3), "book.hidden": counts(4, 4),
      [SUBJECT_NOTES_KIND]: counts(2, 1, 1),
    },
    mapped_by: { item_id: 1, hash: 2, source: 3, path: 4 }, ambiguous: 0, ladder_disagreements: 0, collided: 0, needs_hashing: 0, hashed: 0, registered: 0,
    file_missing: 0, hash_mismatch: 0, removed_not_registered: 0, busy_chunks: 0, last_seq_used: 300, unmatched_sample: [], elapsed_ms: 9,
    subjects_mapped_by: { id: 3, name: 1, created: 2, ambiguous: 1 }, book_items_not_found: 4, unknown_kind_lines: 0,
    ...extra,
  } as never;
}

test("the subject kinds report as three grouped rows after the other kinds, subject notes right after Note; nothing is counted twice", () => {
  const rows = reportRows(report());
  assert.deepEqual(rows.map((row) => row.label), ["Note", "Note on subjects", "Hidden", "Scrape id", "Removed", "tag.name", "tag.link", "Subjects", "Members and sources", "Books"]);
  const byLabel = Object.fromEntries(rows.map((row) => [row.label, [row.inCopy, row.restored, row.already, row.kept, row.notMatched]]));
  assert.deepEqual(byLabel["Subjects"], [13, 7, 5, 1, 0]);
  assert.deepEqual(byLabel["Members and sources"], [21, 17, 3, 0, 1]);
  assert.deepEqual(byLabel["Books"], [54, 44, 5, 2, 3]);
  assert.deepEqual(byLabel["Note on subjects"], [2, 1, 1, 0, 0]);
  assert.deepEqual(byLabel["Note"], [10, 9, 1, 0, 0], "item notes stay apart from subject notes");
  assert.deepEqual(SUBJECT_REPORT_GROUPS.map((group) => [group.label, group.kinds]), [
    ["Subjects", ["subject.names", "subject.info", "subject.state"]],
    ["Members and sources", ["subject.member", "source.def", "source.link"]],
    ["Books", ["book.member", "book.hidden"]],
  ]);
  const listed = rows.flatMap((row) => row.kinds);
  assert.equal(new Set(listed).size, listed.length, "each kind in exactly one row");
  // The groups follow decision restore's panel rows and the kinds of interface.restore (SUBJECT_KINDS, "note.text (subjects)").
  const restoreText = JSON.stringify(contract.decisions.find((entry: { id: string }) => entry.id === "D-2026-12-04-wp0361-restore").decision);
  assert.match(restoreText, /'Subjects' \(subject\.\*\), 'Members and sources' \(subject\.member, source\.def, source\.link\), 'Books' \(book\.member, book\.hidden\)/);
  assert.match(contract.interface.restore.additions, /per_kind covers the eight kinds and 'note\.text \(subjects\)'/);
  // A copy without subject kinds (an older safety copy) still shows the rows, with zeros; in-copy falls back to lines_per_kind.
  const old = reportRows(report({ per_kind: { "note.text": counts(10, 10) } }));
  assert.deepEqual(old.find((row) => row.label === "Subjects")?.inCopy, 4, "the copy's own line count when per_kind has no entry");
  assert.deepEqual(old.find((row) => row.label === "Books")?.inCopy, 50);
  assert.deepEqual(old.find((row) => row.label === "Members and sources")?.inCopy, 0);
});

test("the summary names how subjects were found and the book items not found, from subjects_mapped_by and book_items_not_found", () => {
  assert.equal(subjectsSummaryText(report()), "Subjects found by: same subject 3 · name 1 · made new 2 · ambiguous, made new 1; book items not found: 4.");
  assert.equal(subjectsSummaryText(report({ unknown_kind_lines: 1_204 })), "Subjects found by: same subject 3 · name 1 · made new 2 · ambiguous, made new 1; book items not found: 4. Lines of a later version not understood: 1,204.");
  assert.equal(subjectsSummaryText(report({ subjects_mapped_by: undefined, book_items_not_found: undefined, unknown_kind_lines: undefined })), null, "a report of an earlier build has no such line");
  const restore = contract.interface.restore.additions as string;
  for (const field of ["subjects_mapped_by", "book_items_not_found", "unknown_kind_lines"]) assert.ok(restore.includes(field), field);
  const keys = JSON.stringify(contract.decisions.find((entry: { id: string }) => entry.id === "D-2026-12-04-wp0361-restore").decision);
  assert.match(keys, /subjects_mapped_by \{id, name, created, ambiguous\}/);
  const api = readFileSync(join(desktop, "src", "features", "sourcebook", "sourcebookApi.ts"), "utf8");
  assert.match(api, /subjects_mapped_by\?: Record<string, number>;\n\s+book_items_not_found\?: number;\n\s+unknown_kind_lines\?: number;/);
});

test("the table renders the grouped rows with their kinds named for agents, and the subjects line; a damaged copy shows dashes and no subjects line", () => {
  const ui = render(createElement(ReportTable, { shown: { report: report(), mode: "preview", sourceDir: "F:\\copy" }, running: false }));
  const cells = (key: string) => [...ui.getByTestId(`sb-safety-report-${key}`).querySelectorAll("th, td")].map((cell) => cell.textContent);
  assert.deepEqual(cells("subjects"), ["Subjects", "13", "7", "5", "1", "0"]);
  assert.deepEqual(cells("members-and-sources"), ["Members and sources", "21", "17", "3", "0", "1"]);
  assert.deepEqual(cells("books"), ["Books", "54", "44", "5", "2", "3"]);
  assert.deepEqual(cells("subject-notes"), ["Note on subjects", "2", "1", "1", "0", "0"]);
  assert.deepEqual(cells("note.text"), ["Note", "10", "9", "1", "0", "0"]);
  assert.equal(ui.getByTestId("sb-safety-report-books").getAttribute("data-kinds"), "book.member book.hidden");
  assert.equal(within(ui.getByTestId("sb-safety-report-subjects")).getByRole("rowheader").getAttribute("title"), "subject.names, subject.info, subject.state");
  assert.equal(ui.getByTestId("sb-safety-report-subjects-summary").textContent, "Subjects found by: same subject 3 · name 1 · made new 2 · ambiguous, made new 1; book items not found: 4.");
  assert.ok(ui.queryByTestId("sb-safety-report-subject.names") === null, "the subject kinds have no rows of their own");
  cleanup();

  const damaged = report({ source: { segments: 1, bytes: 900, lines: 300, last_good_seq: 56, head_sha: "ef".repeat(32), damage: { segment: "s.jsonl", line_in_segment: 57, seq: 57, reason: "a changed byte" }, torn_tail: false, bound_store_id: null, lines_per_kind: { "subject.names": 4, "subject.info": 4 } }, per_kind: {} });
  const page = render(createElement(ReportTable, { shown: { report: damaged, mode: "restore", sourceDir: "F:\\copy" }, running: false }));
  assert.deepEqual([...page.getByTestId("sb-safety-report-subjects").querySelectorAll("th, td")].map((cell) => cell.textContent), ["Subjects", "8", "–", "–", "–", "–"]);
  assert.ok(page.queryByTestId("sb-safety-report-subjects-summary") === null);
});

test("the panel stays Options-safe: digits through groupDigits, no locale formatter (WP-0340), no new agent ids", () => {
  const panel = readFileSync(join(desktop, "src", "features", "sourcebook", "SafetyCopyPanel.tsx"), "utf8");
  assert.doesNotMatch(panel, /\.toLocale(?:String|TimeString|DateString)\s*\(|\bIntl\b/);
  const added = panel.slice(panel.indexOf("export const SUBJECT_REPORT_GROUPS"), panel.indexOf("const n = groupDigits;"));
  assert.ok(added.includes("${n(mapped?.id)}") && added.includes("${n(report.book_items_not_found)}"), "counts go through groupDigits");
  assert.doesNotMatch(added, /data-agent-action-id/);
});
