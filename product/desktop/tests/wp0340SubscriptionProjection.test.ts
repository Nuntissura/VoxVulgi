import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { beginSubscriptionMediaRequest, loadSubscriptionMediaProjection, loadSubscriptionSummaryProjection, retainUnchangedProjection, subscriptionPageIncludingSelection } from "../src/lib/subscriptionMediaProjection";
import { classifySafeAgentActions } from "../src/lib/agentUiAudit";
import ts from "typescript";
import { SubscriptionMediaController, type SubscriptionMediaReader, type SubscriptionMediaScope } from "../src/components/archiver/subscriptionMediaController";
import { readDesktopBackendSource } from "./support/desktopBackendSource.ts";

const empty = () => ({ downloaded: [], deleted: [], pending: [] });

test("summary commits canonical rows and full archive projection together, never derives counts from loaded media", async () => {
  const request = { generation: 1, queryKey: "recurring" };
  const canonical = { rows: [{ id: "A", title: "Channel", source_url: "https://youtube.com/@channel/videos", last_checked_at_ms: 42, upstream_total: 2000 }], archive: { A: 1501 } };
  assert.deepEqual(await loadSubscriptionSummaryProjection(request, () => request, async () => canonical), { kind: "ready", value: canonical });
  for (const bad of [{ rows: canonical.rows, archive: null }, { rows: canonical.rows, archive: { A: -1 } }, { rows: null, archive: canonical.archive }]) {
    const result = await loadSubscriptionSummaryProjection(request, () => request, async () => bad as unknown as typeof canonical);
    assert.equal(result.kind, "failed");
  }
  assert.equal((await loadSubscriptionSummaryProjection(request, () => request, async () => { throw new Error("read_admission_timeout"); })).kind, "failed");
  for (const fields of [{ id: "A" }, { ...canonical.rows[0], last_checked_at_ms: undefined }, { ...canonical.rows[0], upstream_total: undefined }, { ...canonical.rows[0], last_checked_at_ms: NaN }, { ...canonical.rows[0], upstream_total: -1 }, { ...canonical.rows[0], id: "" }, { ...canonical.rows[0], title: null }]) {
    assert.equal((await loadSubscriptionSummaryProjection(request, () => request, async () => ({ rows: [fields], archive: {} }) as unknown as typeof canonical)).kind, "failed");
  }
  const neverChecked = { ...canonical, rows: [{ ...canonical.rows[0], last_checked_at_ms: null, upstream_total: null }] };
  assert.equal((await loadSubscriptionSummaryProjection(request, () => request, async () => neverChecked)).kind, "ready");
});

test("late summary cannot clobber a saved row, newer refresh or hidden view", async () => {
  for (const next of [{ generation: 2, queryKey: "recurring" }, { generation: 1, queryKey: "hidden" }]) {
    for (const fail of [false, true]) {
      const request = { generation: 1, queryKey: "recurring" };
      let current = request;
      let settle!: () => void;
      const pending = loadSubscriptionSummaryProjection(request, () => current, () => new Promise<{ rows: { id: string }[]; archive: Record<string, number> }>((resolve, reject) => {
        settle = () => fail ? reject(new Error("old read failed")) : resolve({ rows: [], archive: {} });
      }));
      current = next; settle();
      assert.deepEqual(await pending, { kind: "stale" });
    }
  }
});

test("unchanged polling values retain reference and UI wiring does not depend on whole selected row", () => {
  const previous = [{ id: "A", last_checked_at_ms: 12 }];
  assert.equal(retainUnchangedProjection(previous, [{ id: "A", last_checked_at_ms: 12 }]), previous);
  assert.notEqual(retainUnchangedProjection(previous, [{ id: "A", last_checked_at_ms: 13 }]), previous);
  const source = readFileSync(new URL("../src/pages/LibraryPage.tsx", import.meta.url), "utf8");
  assert.match(source, /await Promise.all\(\[refreshSubscriptionSummary\(\), refreshActiveRefreshIds\(\)/);
  assert.match(source, /intervalMs: ACTIVE_REFRESH_IDS_DEFER_MS/);
  assert.doesNotMatch(source, /const archiveStatsTimer/);
  assert.match(source, /summaryGeneration === projectionGenerationRef.current.summary/);
  const save = source.slice(source.indexOf("async function saveSubscription("), source.indexOf("async function setSubscriptionManualStatus("));
  assert.ok(save.indexOf("projectionGenerationRef.current.summary += 1") < save.indexOf("setSubscriptions((rows)"));
  const browser = readFileSync(new URL("../src/components/archiver/SubscriptionBrowser.tsx", import.meta.url), "utf8");
  assert.match(browser, /data-testid=\{`subscription-row-\$\{row.id\}`\}/);
  assert.match(browser, /totalCount=\{rows.length\}/);
  assert.match(source, /subscriptionSummaryReady && !subscriptionSummaryError, now/);
});

const sourceScope = (subscriptionId: string, offset = 0): SubscriptionMediaScope => ({ subscriptionId, query: "", view: "available", offset, limit: 200 });
const emptyReader = (): SubscriptionMediaReader => ({ library: async () => ({ items: [], filtered_total: 0 }), jobs: async () => ({ jobs: [], filtered_total: 0 }) });

test("actual source media controller retains its confirmed page and selected page offset on same-owner refresh failure", async () => {
  const controller = new SubscriptionMediaController();
  const scope = sourceScope("A", 400);
  controller.select(scope);
  const first = await controller.read(scope, emptyReader());
  assert.equal(first.kind, "ready");
  const failed = await controller.read(scope, { ...emptyReader(), library: async (request) => {
    assert.equal(request.subscriptionId, "A");
    assert.equal(request.offset, 400);
    assert.equal(request.limit, 200);
    throw new Error("read_admission_timeout");
  } });
  assert.equal(failed.kind, "failed");
  if (first.kind === "ready" && failed.kind === "failed") assert.equal(failed.retained, first.page);
  assert.equal(controller.loading, false);
  controller.select(sourceScope("B"));
  const newOwnerFailure = await controller.read(sourceScope("B"), { ...emptyReader(), library: async () => { throw new Error("B failed"); } });
  assert.equal(newOwnerFailure.kind, "failed");
  if (newOwnerFailure.kind === "failed") assert.equal(newOwnerFailure.retained, null, "A's confirmed rows cannot appear under B");
  const ui = readFileSync(new URL("../src/components/archiver/SubscriptionMedia.tsx", import.meta.url), "utf8");
  assert.match(ui, /usePagedRows<MediaRow>\(\{ queryKey: key/);
  assert.match(ui, /rows.refresh\(\{ preserveRange: true \}\)/);
  assert.match(ui, /rows.error && <p role="alert"/);
  assert.match(ui, /\[subscriptionId, query, view\]/, "polling and page navigation do not clear stable-ID selections");
});

test("actual source media controller refuses stale success or failure after a source switch, retry or unmount", async () => {
  for (const reject of [false, true]) {
    for (const change of ["source", "retry", "unmount"] as const) {
      const controller = new SubscriptionMediaController();
      const a = sourceScope("A");
      controller.select(a);
      let settle!: () => void;
      const reader: SubscriptionMediaReader = { ...emptyReader(), library: () => new Promise((resolve, fail) => { settle = () => reject ? fail(new Error("old read failed")) : resolve({ items: [], filtered_total: 0 }); }) };
      const old = controller.read(a, reader);
      if (change === "source") controller.select(sourceScope("B"));
      if (change === "retry") await controller.read(a, emptyReader());
      if (change === "unmount") controller.cancel();
      settle();
      assert.deepEqual(await old, { kind: "stale" });
    }
  }
});

test("actual controller distinguishes empty canonical results from malformed replies and reads pending jobs independently", async () => {
  const controller = new SubscriptionMediaController();
  const scope = sourceScope("A");
  controller.select(scope);
  const emptyPage = await controller.read(scope, emptyReader());
  assert.deepEqual(emptyPage, { kind: "ready", page: { kind: "media", items: [], total: 0 } });
  for (const bad of [{ items: [] }, { items: [], filtered_total: -1 }, { items: null, filtered_total: 3 }]) {
    const result = await controller.read(scope, { ...emptyReader(), library: async () => JSON.parse(JSON.stringify(bad)) });
    assert.equal(result.kind, "failed");
  }
  const pending: SubscriptionMediaScope = { ...scope, view: "pending", query: "video outside first page", offset: 200 };
  controller.select(pending);
  const result = await controller.read(pending, { library: async () => { throw new Error("pending must not read the media slice"); }, jobs: async (request) => {
    assert.equal(request.subscriptionId, "A"); assert.equal(request.query, pending.query); assert.equal(request.offset, 200);
    return { jobs: [{ id: "pending-beyond-page", target_title: "Video", params_json: "{}", status: "queued" }], filtered_total: 1301 };
  } });
  assert.equal(result.kind, "ready");
  if (result.kind === "ready") { assert.equal(result.page.total, 1301); assert.equal(result.page.kind, "pending"); }
});

test("a saved selection outside the first200 matching canonical rows stays visible without rendering the whole list", () => {
  const rows = Array.from({ length: 501 }, (_, i) => ({ id: `sub-${i}` }));
  const page = subscriptionPageIncludingSelection(rows, 200, "sub-500");
  assert.equal(page.length, 200);
  assert.equal(page[0], rows[500]);
  assert.equal(new Set(page.map((row) => row.id)).size, 200);
  assert.deepEqual(subscriptionPageIncludingSelection(rows, 200, "sub-1"), rows.slice(0, 200));
  assert.deepEqual(subscriptionPageIncludingSelection(rows.slice(0, 10), 200, "sub-500"), rows.slice(0, 10));
  assert.deepEqual(subscriptionPageIncludingSelection(rows, 0, "sub-500"), []);
});

test("subscription media distinguishes canonical empty success, read failure and malformed response", async () => {
  const id = { generation: 1, queryKey: "videos" };
  assert.deepEqual(await loadSubscriptionMediaProjection(id, () => id, async () => empty()), { kind: "ready", value: empty() });
  const failed = await loadSubscriptionMediaProjection(id, () => id, async () => { throw new Error("read_admission_timeout"); });
  assert.equal(failed.kind, "failed");
  if (failed.kind === "failed") assert.match(failed.message, /read_admission_timeout/);
  const incomplete = await loadSubscriptionMediaProjection(id, () => id, async () => ({ downloaded: [] } as ReturnType<typeof empty>));
  assert.equal(incomplete.kind, "failed");
});

test("late success or failure cannot replace a different selection or newer retry of the same selection", async () => {
  for (const reject of [false, true]) {
    for (const next of [{ generation: 1, queryKey: "shorts" }, { generation: 2, queryKey: "videos" }]) {
      let current = { generation: 1, queryKey: "videos" };
      let settle!: () => void;
      const pending = loadSubscriptionMediaProjection(current, () => current, () => new Promise<ReturnType<typeof empty>>((resolve, fail) => {
        settle = () => reject ? fail(new Error("old request failed")) : resolve(empty());
      }));
      current = next;
      settle();
      assert.deepEqual(await pending, { kind: "stale" });
    }
  }
});

test("old captured A callback cannot invalidate an in-flight B load or change its owner/loading state", async () => {
  let generation = 0;
  const selected = "B";
  let owner = "B";
  let loading = true;
  const begin = (captured: string) => beginSubscriptionMediaRequest(captured, selected, () => ++generation);
  const b = begin("B")!;
  let finishB!: () => void;
  const pendingB = loadSubscriptionMediaProjection(b, () => ({ generation, queryKey: selected }),
    () => new Promise<ReturnType<typeof empty>>((resolve) => { finishB = () => resolve(empty()); }));
  const oldA = begin("A");
  if (oldA) { owner = "A"; loading = true; }
  assert.equal(oldA, null);
  assert.equal(generation, b.generation);
  assert.equal(owner, "B");
  finishB();
  const result = await pendingB;
  assert.equal(result.kind, "ready");
  if (result.kind === "ready") loading = false;
  assert.equal(loading, false);
  const controller = new SubscriptionMediaController();
  const scopeB = sourceScope("B"); controller.select(scopeB);
  let resolveB!: () => void;
  const currentB = controller.read(scopeB, { ...emptyReader(), library: () => new Promise((resolve) => { resolveB = () => resolve({ items: [], filtered_total: 0 }); }) });
  assert.equal(controller.loading, true);
  assert.deepEqual(await controller.read(sourceScope("A"), { ...emptyReader(), library: async () => { throw new Error("stale A must never issue IPC"); } }), { kind: "stale" });
  assert.equal(controller.loading, true, "stale captured A cannot clear or replace B's in-flight state");
  resolveB(); assert.equal((await currentB).kind, "ready"); assert.equal(controller.loading, false);
});

test("saved subscription selection is reconciled before fallible library attachment and bypasses list filters", () => {
  const source = readFileSync(new URL("../src/pages/LibraryPage.tsx", import.meta.url), "utf8");
  const save = source.slice(source.indexOf("async function saveSubscription("), source.indexOf("async function setSubscriptionManualStatus("));
  const attach = save.indexOf('"youtube_subscriptions_set_library"');
  for (const action of ["setSubscriptions((rows)", "setSubscriptionStatusFilter(\"all\")", "setSubscriptionGroupFilterId(\"\")", "setAttentionFilter(null)", "setSubscriptionSearch(saved.source_url)", "setSelectedSubscriptionId(saved.id)"]) {
    assert.ok(save.indexOf(action) >= 0 && save.indexOf(action) < attach, action);
  }
  assert.match(save, /Subscription was saved, but attaching its library failed/);
  assert.match(save, /if \(startIndexing && !payload.id && !attachmentNotice\)/);
  assert.match(source, /<SubscriptionMedia key=\{sub.id\}/);
  const media = readFileSync(new URL("../src/components/archiver/SubscriptionMedia.tsx", import.meta.url), "utf8");
  assert.match(media, /usePagedRows<MediaRow>\(\{ queryKey: key/);
  assert.match(media, /JSON.stringify\(\[subscriptionId, query, settledQuery, view/);
  assert.match(media, /subscriptions.media.reload/);
});

test("subscription UI declares bounded non-secret product controls using original handlers", () => {
  const source = readFileSync(new URL("../src/pages/LibraryPage.tsx", import.meta.url), "utf8");
  const entry = readFileSync(new URL("../src/components/archiver/SubscriptionEntry.tsx", import.meta.url), "utf8");
  const browser = readFileSync(new URL("../src/components/archiver/SubscriptionBrowser.tsx", import.meta.url), "utf8");
  const sourceEditor = readFileSync(new URL("../src/components/archiver/SubscriptionSourceEditor.tsx", import.meta.url), "utf8");
  const controls = source + entry + sourceEditor;
  for (const id of ["subscriptions.title", "subscriptions.source-url", "subscriptions.search", "subscriptions.edit-name", "subscriptions.edit-source-url"]) {
    assert.ok(controls.includes(id) || (id === "subscriptions.source-url" && entry.includes("${actionPrefix}.source-url")));
    assert.ok(classifySafeAgentActions("input", "textbox", false, false, id, "reversible_state_change", "text").includes("set_value"));
  }
  for (const id of ["subscriptions.filter-status", "subscriptions.filter-group", "subscriptions.sort", "subscriptions.library"]) {
    assert.ok(source.includes(`data-agent-action-id="${id}"`));
    assert.ok(classifySafeAgentActions("select", "combobox", false, false, id, "read_only", "select").includes("select_option"));
  }
  assert.match(source, /onSaveOnly=\{\(\) => void saveSubscription\(false\)\}/);
  assert.match(source, /onSubmit=\{\(\) => void saveSubscription\(subscriptionEditId === null\)\}/);
  assert.match(source, /onClick=\{\(\) => queueSubscription\(sub.id\)\}\s+data-agent-action-id=\{`subscriptions.check.\$\{sub.id\}`\}/);
  assert.ok(classifySafeAgentActions("button", "button", false, false, "subscriptions.check.example", "reversible_state_change").includes("activate_product_action"));
  assert.match(browser, /subscriptions\.edit\.\$\{row\.id\}.*onEdit\(row\.id\).*Edit/);
  assert.ok(classifySafeAgentActions("button", "button", false, false, "subscriptions.edit.example", "read_only").includes("activate_product_action"));
  assert.match(source, /Does not resume unrelated jobs/);
});

function actualSaveSubscription(context: Record<string, unknown>): (index: boolean) => Promise<unknown> {
  const source = readFileSync(new URL("../src/pages/LibraryPage.tsx", import.meta.url), "utf8");
  const parsed = ts.createSourceFile("LibraryPage.tsx", source, ts.ScriptTarget.ES2022, true, ts.ScriptKind.TSX);
  let declaration: ts.FunctionDeclaration | undefined;
  function visit(node: ts.Node) {
    if (ts.isFunctionDeclaration(node) && node.name?.text === "saveSubscription") declaration = node;
    ts.forEachChild(node, visit);
  }
  visit(parsed);
  assert.ok(declaration, "execute the actual current host action");
  const javascript = ts.transpileModule(`${declaration.getText(parsed)}\nreturn saveSubscription;`, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None } }).outputText;
  const save = new Function(...Object.keys(context), javascript)(...Object.values(context));
  assert.equal(typeof save, "function");
  return save;
}

test("the actual Save action never checks, while explicit Subscribe indexes only its saved source", async () => {
  for (const [editing, indexing, attachmentFails] of [[false, false, false], [true, false, false], [true, true, false], [false, true, false], [false, true, true]] as const) {
    const calls: string[] = [];
    const saved = { id: "canonical-saved-source", title: "Saved source", source_url: "https://www.youtube.com/@source/videos", last_checked_at_ms: null };
    let selected: string | null = null;
    const nothing = () => {};
    const save = actualSaveSubscription({
      subscriptionEditId: editing ? saved.id : null,
      subscriptionTitle: editing ? saved.title : "", subscriptionUrl: saved.source_url,
      subscriptionFolderMap: "", subscriptionOutputDirOverride: "", subscriptionLibraryId: "library",
      activeVideoLibrary: { id: "library" }, subscriptionActive: true, subscriptionPresetId: "",
      subscriptionGroupIds: [], subscriptionRefreshIntervalMinutes: 60,
      minSubscriptionRefreshIntervalMinutes: 5, maxSubscriptionRefreshIntervalMinutes: 10080,
      subscriptions: [], refreshEpochRef: { current: 0 }, projectionGenerationRef: { current: { summary: 0 } },
      setBusy: nothing, setError: nothing, setNotice: nothing,
      setSubscriptions: () => { calls.push("visible-saved-row"); }, setSubscriptionsListState: nothing,
      setSubscriptionGroupFilterId: nothing, setSubscriptionStatusFilter: nothing,
      setSubscriptionTypeFilter: nothing, setAttentionFilter: nothing, setSubscriptionSearch: nothing,
      setSelectedSubscriptionId: (id: string) => { selected = id; calls.push("select-saved-row"); },
      setSubscriptionDetailTab: nothing, resetSubscriptionEditor: nothing,
      refresh: async () => { calls.push("refresh"); }, confirm: async () => true,
      invoke: async (command: string, args: { id?: string; request?: { title: string } }) => {
        calls.push(command);
        if (command === "youtube_subscriptions_find_known_source") return null;
        if (command === "youtube_subscriptions_preview_output_dir") return { exists: true, uses_output_override: false, path: args.request?.title === saved.title ? "canonical-existing-folder" : "proposed-default-folder" };
        if (command === "youtube_subscriptions_upsert") return saved;
        if (command === "youtube_subscriptions_subscribe") return { disposition: "created", subscription: saved };
        if (command === "youtube_subscriptions_set_library") {
          assert.equal(selected, saved.id, "persistence and visible selection precede fallible attachment");
          if (attachmentFails) throw new Error("attachment unavailable");
          return saved;
        }
        if (command === "youtube_subscriptions_queue_one") {
          assert.equal(args.id, saved.id);
          return [{ id: "only-this-source-refresh" }];
        }
        throw new Error(`Unexpected command: ${command}`);
      },
    });
    await save(indexing);
    assert.ok(calls.includes(editing ? "youtube_subscriptions_upsert" : "youtube_subscriptions_subscribe"));
    assert.equal(calls.includes("youtube_subscriptions_find_known_source"), !editing);
    assert.equal(calls.includes("youtube_subscriptions_set_library"), editing, "creating or reusing a pasted source cannot overwrite the canonical returned library");
    if (editing) {
      assert.ok(calls.indexOf("visible-saved-row") < calls.indexOf("youtube_subscriptions_set_library"));
      assert.ok(calls.indexOf("select-saved-row") < calls.indexOf("youtube_subscriptions_set_library"));
    }
    assert.equal(calls.filter((command) => command === "youtube_subscriptions_queue_one").length, !editing && indexing ? 1 : 0);
    assert.ok(!calls.some((command) => /queue_all|update_all|resume/.test(command)));
    assert.ok(!calls.includes("youtube_subscriptions_seed_archive_scan"), "a changed saved destination must not seed the proposed default folder");
  }
});

test("known sources skip folder preview and concurrent duplicates skip indexing and archive seeding", async () => {
  const sourceUrl = "https://www.youtube.com/@Source/videos?si=tracking";
  const cases = [
    { found: true, active: true, sourceStatus: "normal", override: "", statusLabel: "" },
    { found: true, active: false, sourceStatus: "normal", override: "F:/archive", statusLabel: " (stopped)" },
    { found: true, active: false, sourceStatus: "deleted", override: "", statusLabel: " (marked deleted)" },
    { found: false, active: true, sourceStatus: "normal", override: "", statusLabel: "" },
  ];
  for (const { found, active, sourceStatus, override, statusLabel } of cases) {
    const existing = { id: "existing-source", title: "Saved source", active, source_status: sourceStatus };
    const calls: string[] = [];
    let notice: string | null = null;
    let projected = false;
    const nothing = () => {};
    const save = actualSaveSubscription({
      subscriptionEditId: null, subscriptionTitle: "", subscriptionUrl: sourceUrl,
      subscriptionFolderMap: "", subscriptionOutputDirOverride: override, subscriptionLibraryId: "library",
      activeVideoLibrary: { id: "library" }, subscriptionActive: true, subscriptionPresetId: "",
      subscriptionGroupIds: [], subscriptionRefreshIntervalMinutes: 60,
      minSubscriptionRefreshIntervalMinutes: 5, maxSubscriptionRefreshIntervalMinutes: 10080,
      setBusy: nothing,
      setError: (message: string | null) => { if (message) throw new Error(message); },
      setNotice: (message: string | null) => { notice = message; },
      setSubscriptions: () => { projected = true; },
      resetSubscriptionEditor: nothing, refresh: async () => {},
      confirm: async () => { calls.push("confirm"); return true; },
      invoke: async (command: string, args: { sourceUrl?: string }) => {
        calls.push(command);
        if (command === "youtube_subscriptions_find_known_source") {
          assert.equal(args.sourceUrl, sourceUrl);
          return found ? existing : null;
        }
        if (command === "youtube_subscriptions_preview_output_dir") return { exists: true, uses_output_override: false, path: "proposed-folder" };
        if (command === "youtube_subscriptions_subscribe") return { disposition: found && (!active || sourceStatus === "deleted") ? "restarted" : "already_known", subscription: existing };
        throw new Error(`Unexpected command: ${command}`);
      },
    });
    await save(true);
    // K5: adding a stopped source again restarts the same subscription, without a folder question.
    const stopped = found && (!active || sourceStatus === "deleted");
    assert.deepEqual(calls, stopped ? ["youtube_subscriptions_find_known_source", "youtube_subscriptions_subscribe"] : found ? ["youtube_subscriptions_find_known_source"] : [
      "youtube_subscriptions_find_known_source", "youtube_subscriptions_preview_output_dir", "confirm", "youtube_subscriptions_subscribe",
    ]);
    assert.equal(projected, false);
    assert.equal(notice, stopped
      ? "Restarted the subscription you already had: “Saved source”. Its videos, metadata and removals are kept."
      : `Already subscribed to “Saved source”${statusLabel}.`);
  }
});

test("Tauri exposes source lookup and the atomic subscription outcome", () => {
  const source = readDesktopBackendSource();
  assert.match(source, /async fn youtube_subscriptions_find_known_source[\s\S]*?store\.desktop_find_known_youtube_subscription\(&paths, &source_url\)/);
  assert.match(source, /async fn youtube_subscriptions_subscribe[\s\S]*?store\.desktop_save_youtube_subscription\(&paths, subscription, true\)/);
  assert.match(source, /youtube_subscriptions_find_known_source,/);
  assert.match(source, /youtube_subscriptions_subscribe,/);
});
