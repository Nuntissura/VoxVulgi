import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";

// WP-0364 MT-03: Send to Facial… in the Sourcebook gallery toolbar and its one status line (VV-0364-POLICY-020
// to 023; lead decisions facial-input, ui), against a fake sourcebook_invoke serving the gallery and the
// sourcebook.facial.* and run commands of interface.commands.
registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });
dom.window.HTMLElement.prototype.scrollTo = () => {};
const clipboard: string[] = [];
Object.defineProperty(dom.window.navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => { clipboard.push(text); } } });

const FOLDER_ID = "9c1f4be07a2d83c65e1f0a7b44d29e8133c0f5a6d7e2b9184c3a6f05d1e8b27a";
const FOLDER_PATH = `E:\\VoxVulgi_data\\handoff\\${FOLDER_ID}`;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const noon = new Date(2026, 10, 29, 12).getTime();
const items = [
  { id: "item-a", title: "Stage photo 1", media_path: "D:\\m\\a.jpg", width: 1080, height: 1350, created_at_ms: noon },
  { id: "item-b", title: "Stage clip", media_path: "D:\\m\\b.mkv", width: 1920, height: 1080, created_at_ms: noon - 1000 },
  { id: "item-c", title: "Airport", media_path: "D:\\m\\c.jpg", width: 800, height: 1000, created_at_ms: noon - 2000 },
].map((item) => ({ ...item, duration_ms: null, canonical_service: null, source_uri: item.media_path, source_type: "local", container: null, video_codec: null, audio_codec: null, thumbnail_path: null, file_status: "available" }));

type Failure = { code: string; message: string };
const calls: Array<{ command: string; input: Record<string, unknown>; operationId: string | null }> = [];
const opened: string[] = [];
const failures: Record<string, Failure[]> = {};
let preview: Record<string, unknown>;
let run: { run_id: string; reads: number; runningReads: number; cancelled: boolean; failWith: Failure | null } | null = null;
let facialFailure: Failure | null = null;
const of = (command: string) => calls.filter((call) => call.command === command);
const facialReport = { folder_id: FOLDER_ID, folder_path: FOLDER_PATH, pictures: 2, placed_now: 2, already: 0, linked: 2, copied: 0, conflicts: 0, removed_since: 0, same_picture_twice: 0, videos_left_out: 1, unreadable: 0, bytes_copied: 0 };

function sourcebook(command: string, input: Record<string, unknown>, operationId: string | null) {
  const queued = failures[command]?.shift();
  if (queued) throw queued;
  const view = input.view;
  const query = typeof input.query === "string" ? input.query.toLowerCase() : "";
  const inView = () => items.filter((item) => !query || item.title.toLowerCase().includes(query))
    .filter((item) => view === "pictures" ? item.media_path.endsWith(".jpg") : view === "videos" ? item.media_path.endsWith(".mkv") : view === "favourites" ? (input.favourite_ids as string[]).includes(item.id) : view === "hidden" ? false : true);
  switch (command) {
    case "sourcebook.gallery.page": {
      const rows = inView();
      return { rows: rows.map((item) => ({ ...item, kind: item.media_path.endsWith(".mkv") ? "video" : "image", sb_full: true, sb_hidden: false, sb_has_note: false })), next_cursor: null, plan: "index_walk", chunks: 1, scanned: rows.length, elapsed_ms: 1 };
    }
    case "sourcebook.gallery.count": return { total: inView().length, exact: true, elapsed_ms: 1 };
    case "sourcebook.gallery.rows": return { rows: [], missing: [], elapsed_ms: 1 };
    case "sourcebook.facial.preview": return preview;
    case "sourcebook.facial.make":
      run = { run_id: operationId!, reads: 0, runningReads: run?.runningReads ?? 1, cancelled: false, failWith: facialFailure };
      return { run_id: operationId };
    case "sourcebook.run.cancel": run!.cancelled = true; return { cancelled: true, state: "running" };
    case "sourcebook.run.status": {
      assert.equal(input.run_id, run!.run_id);
      run!.reads += 1;
      const base = { run_id: run!.run_id, kind: "facial", started_at_ms: 1, phase: "place" };
      if (run!.cancelled) return { ...base, state: "cancelled", progress: { done: 1, total: 2 }, ended_at_ms: 2, report: null, error: null };
      if (run!.reads <= run!.runningReads) return { ...base, state: "running", progress: { done: 1, total: 2 }, ended_at_ms: null, report: null, error: null };
      if (run!.failWith) return { ...base, state: "failed", progress: null, ended_at_ms: 2, report: null, error: run!.failWith };
      return { ...base, state: "done", progress: { done: 2, total: 2 }, ended_at_ms: 2, report: facialReport, error: null };
    }
    default: throw new Error(`unexpected sourcebook command ${command}`);
  }
}

let revision = 1;
const values: Record<string, string> = { "voxvulgi.v1.library.favorites": "[]" };
const snapshot = () => ({ schema_version: 1, revision, values: { ...values }, migration: { status: "isolated_new", origin: "isolated", legacy_key_count: 0 } });
Object.assign(dom.window, {
  fetch: async () => ({ status: 404, blob: async () => new Blob([]) }),
  __TAURI_INTERNALS__: {
    convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${encodeURIComponent(path)}`,
    transformCallback: () => 1,
    invoke: async (command: string, args: Record<string, unknown>) => {
      switch (command) {
        case "plugin:event|listen": return 1;
        case "desktop_ui_preferences_snapshot": return snapshot();
        case "sourcebook_invoke": {
          const call = { command: args.command as string, input: args.input as Record<string, unknown>, operationId: (args.operationId as string | null) ?? null };
          calls.push(call);
          return sourcebook(call.command, call.input, call.operationId);
        }
        case "shell_open_path": opened.push(args.path as string); return { path: args.path, method: "shell_open_path" };
        case "media_asset_allow": return args.path;
        default: throw new Error(`unexpected command ${command}`);
      }
    },
  },
});

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { FACIAL_HIDDEN_TEXT } = await import("../src/features/sourcebook/FacialFolderBar.tsx");

beforeEach(() => {
  calls.length = 0;
  opened.length = 0;
  clipboard.length = 0;
  run = null;
  facialFailure = null;
  preview = { pictures: 2, videos_left_out: 1, need_hashing: 0, over_limit: false, folder_id: FOLDER_ID, elapsed_ms: 3 };
  for (const key of Object.keys(failures)) delete failures[key];
});
afterEach(cleanup);

async function renderPage(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: "Open picture 1: Stage photo 1" });
  return ui;
}
type Ui = Awaited<ReturnType<typeof renderPage>>;
const sendButton = (ui: Ui) => ui.getByRole("button", { name: "Send to Facial…" }) as HTMLButtonElement;
const line = (ui: Ui) => ui.getByTestId("sb-gallery-facial-line");
const kinds = (ui: Ui) => within(ui.getByRole("group", { name: "Kind" }));
function undeclaredControls(root: ParentNode) {
  return [...root.querySelectorAll("button, input, select")].filter((element) =>
    !element.getAttribute("data-agent-action-id") || !element.getAttribute("data-agent-effect-class") ||
    (element.tagName === "INPUT" && (element as HTMLInputElement).type !== "checkbox" && !element.getAttribute("data-agent-input-kind")));
}

test("Send to Facial… sits in the toolbar, counts the whole view server-side, makes the folder with an operation id, shows progress and the ready line", async (t) => {
  const ui = await renderPage(t);
  const send = sendButton(ui);
  assert.ok(send.closest(".sb-strip"), "the button is in the gallery toolbar");
  assert.equal(send.getAttribute("data-agent-action-id"), "sb-gallery-facial");
  assert.equal(send.getAttribute("data-agent-effect-class"), "read_only");
  assert.equal(ui.queryByTestId("sb-gallery-facial-line"), null, "no line until asked");
  assert.equal(of("sourcebook.facial.preview").length, 0, "nothing is counted before the button is pressed");

  fireEvent.click(send);
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "confirm"));
  assert.deepEqual(of("sourcebook.facial.preview")[0].input, { view: "all", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.equal(of("sourcebook.facial.preview")[0].operationId, null, "the preview is a read");
  assert.ok(line(ui).previousElementSibling?.classList.contains("sb-strip"), "the line sits under the toolbar");
  assert.match(line(ui).textContent ?? "", /^Make a Facial folder with the 2 pictures of this view\? Videos are left out\./);
  assert.deepEqual(undeclaredControls(ui.container), []);
  const make = within(line(ui)).getByRole("button", { name: "Make folder" });
  assert.equal(make.getAttribute("data-agent-action-id"), "sb-gallery-facial-make");
  assert.equal(make.getAttribute("data-agent-effect-class"), "reversible_state_change");
  assert.equal(within(line(ui)).getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), "sb-gallery-facial-cancel");

  fireEvent.click(make);
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "placing"));
  const [call] = of("sourcebook.facial.make");
  assert.deepEqual(call.input, { view: "all", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null, verify: false });
  assert.match(call.operationId ?? "", UUID);
  await waitFor(() => assert.match(line(ui).textContent ?? "", /^Placing 1 of 2…/));
  assert.equal(sendButton(ui).disabled, true, "one Facial run at a time");
  assert.deepEqual(undeclaredControls(ui.container), []);

  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "ready"), { timeout: 3000 });
  assert.match(line(ui).textContent ?? "", /^Facial folder ready: 2 pictures \(2 linked, 0 copied\)\./);
  assert.equal(ui.getByTestId("sb-gallery-facial-path").textContent, FOLDER_PATH);
  assert.ok(ui.getByText("videos left out: 1."));
  const openFolder = within(line(ui)).getByRole("button", { name: "Open folder" });
  assert.equal(openFolder.hasAttribute("data-agent-action-id"), false, "Open folder starts an external program and is no agent action");
  assert.deepEqual(undeclaredControls(ui.container), [openFolder]);
  fireEvent.click(openFolder);
  await waitFor(() => assert.deepEqual(opened, [FOLDER_PATH]));
  const copy = within(line(ui)).getByRole("button", { name: "Copy path" });
  assert.equal(copy.getAttribute("data-agent-action-id"), "sb-gallery-facial-copy-path");
  assert.equal(copy.getAttribute("data-agent-effect-class"), "read_only");
  fireEvent.click(copy);
  await waitFor(() => assert.deepEqual(clipboard, [FOLDER_PATH]));
  assert.ok(ui.getByText("Path copied."));
  assert.equal(sendButton(ui).disabled, false);
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Close" }));
  assert.equal(ui.queryByTestId("sb-gallery-facial-line"), null);
});

test("Pictures with Find sends its view; Hidden disables the button with its sentence; Videos has no pictures", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(kinds(ui).getByRole("button", { name: "Pictures" }));
  fireEvent.change(ui.getByRole("searchbox", { name: "Find" }), { target: { value: "stage" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "1 item"));
  fireEvent.click(sendButton(ui));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "confirm"));
  assert.deepEqual(of("sourcebook.facial.preview").at(-1)!.input, { view: "pictures", query: "stage", favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null });

  fireEvent.click(kinds(ui).getByRole("button", { name: "Hidden" }));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "idle"), "another view drops the question");
  assert.equal(sendButton(ui).disabled, true);
  assert.equal(line(ui).textContent, FACIAL_HIDDEN_TEXT);
  assert.equal(FACIAL_HIDDEN_TEXT, "Send to Facial… is off in the Hidden view: Hidden pictures are not sent to Facial.");

  const before = of("sourcebook.facial.preview").length;
  fireEvent.click(kinds(ui).getByRole("button", { name: "Videos" }));
  await waitFor(() => assert.equal(sendButton(ui).disabled, false));
  assert.equal(ui.queryByTestId("sb-gallery-facial-line"), null);
  fireEvent.click(sendButton(ui));
  await waitFor(() => assert.equal(line(ui).textContent, "There are no pictures in this view.Close"));
  assert.equal(of("sourcebook.facial.preview").length, before, "Videos and Hidden are never sent to the backend");
});

test("more than 20,000 pictures is refused with Narrow the view; a preview error shows its sentence", async (t) => {
  preview = { pictures: 31_840, videos_left_out: 0, need_hashing: 0, over_limit: true, folder_id: null, elapsed_ms: 9 };
  const ui = await renderPage(t);
  fireEvent.click(sendButton(ui));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "over"));
  assert.equal(line(ui).textContent, "This view has 31,840 pictures; Facial takes at most 20,000. Narrow the view with Find or Favourites.Close");
  assert.equal(of("sourcebook.facial.make").length, 0);
  const close = within(line(ui)).getByRole("button", { name: "Close" });
  assert.equal(close.getAttribute("data-agent-action-id"), "sb-gallery-facial-cancel");
  fireEvent.click(close);
  assert.equal(ui.queryByTestId("sb-gallery-facial-line"), null);

  failures["sourcebook.facial.preview"] = [{ code: "BUSY", message: "A restore run is running (run 41)." }];
  fireEvent.click(sendButton(ui));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "error"));
  assert.match(line(ui).textContent ?? "", /^A restore run is running \(run 41\)\./);
});

test("Cancel while placing calls sourcebook.run.cancel; the line says what stays; the need-hashing count shows before Make folder", async (t) => {
  preview = { pictures: 2, videos_left_out: 1, need_hashing: 2, over_limit: false, folder_id: null, elapsed_ms: 3 };
  run = { run_id: "", reads: 0, runningReads: 1_000, cancelled: false, failWith: null };
  const ui = await renderPage(t);
  fireEvent.click(sendButton(ui));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "confirm"));
  assert.match(line(ui).textContent ?? "", /Every picture of the view is sent, not only the ones on screen; 2 get their scrape id first\./);
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Make folder" }));
  await waitFor(() => assert.match(line(ui).textContent ?? "", /Placing 1 of 2…/));
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Cancel" }));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "stopped"), { timeout: 3000 });
  assert.deepEqual(of("sourcebook.run.cancel")[0].input, { run_id: of("sourcebook.facial.make")[0].operationId });
  assert.match(line(ui).textContent ?? "", /^Facial folder stopped after 1 of 2\. What is placed stays; Send to Facial… again completes it\./);
});

test("D2: a failed Facial run shows its {code, message} message, never [object Object], with the code in data-error-code", async (t) => {
  facialFailure = { code: "DAMAGED", message: "A picture changed while it was placed; nothing was overwritten." };
  const ui = await renderPage(t);
  fireEvent.click(sendButton(ui));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "confirm"));
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Make folder" }));
  await waitFor(() => assert.equal(line(ui).getAttribute("data-facial-state"), "error"), { timeout: 3000 });
  assert.equal(line(ui).textContent, "A picture changed while it was placed; nothing was overwritten.Close");
  assert.equal(line(ui).getAttribute("data-error-code"), "DAMAGED");
  assert.doesNotMatch(line(ui).textContent ?? "", /\[object Object\]/);
});
