import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import "./MediaLibraryArchiveReconciliation.css";

type Category = "sources" | "duplicates" | "evidence";
type ExportFiles = { subscriptions_json: string; subscription_entries_csv: string | null };
type SourceRow = { kind: "source"; status: string; title: string; source_url: string; subscription_ids: string[] };
type DuplicateRow = {
  kind: "duplicate"; paths: string[]; item_ids: string[]; sources: { service: string; id: string; title: string | null }[];
};
type EvidenceRow = {
  kind: "evidence"; status: string; export_url: string; media_id: string; subscription_ids: string[];
  subscription_title: string | null; source_url: string | null; item_id: string | null; media_path: string | null;
};
type Page = {
  root_path: string | null; evidence_loaded: boolean; entries_loaded: boolean; ignored_entries: number;
  total: number; rows: (SourceRow | DuplicateRow | EvidenceRow)[];
};

const PAGE_SIZE = 30;
const labels: Record<string, string> = {
  no_linked_videos: "No linked videos",
  unmatched_export: "No matching saved source",
  ambiguous_export: "Multiple matching saved sources",
  unmatched_source: "No matching saved source",
  ambiguous_source: "Multiple matching saved sources",
  source_deleted: "Saved source was removed",
  excluded: "Video was removed from downloads",
  unbound_media: "No canonical library item for this video ID",
  ambiguous_media: "Multiple indexed items for this video ID",
  conflicting_path: "Indexed path has conflicting media IDs",
  not_available: "Library item is unavailable",
  outside_root: "Library item is outside the configured root",
  already_linked: "Already linked",
  recoverable: "Exact link available",
};

function uniqueRowKey(row: SourceRow | DuplicateRow | EvidenceRow) {
  switch (row.kind) {
    case "source": return `${row.status}:${row.source_url}:${row.subscription_ids.join(",")}`;
    case "duplicate": return `path:${row.paths[0]}`;
    case "evidence": return `entry:${row.export_url}:${row.media_id}`;
  }
}

export function MediaLibraryArchiveReconciliation({ onRecovered }: { onRecovered: () => void }) {
  const [category, setCategory] = useState<Category>("sources");
  const [subscriptionsJson, setSubscriptionsJson] = useState("");
  const [entriesCsv, setEntriesCsv] = useState("");
  const [evidence, setEvidence] = useState<ExportFiles | null>(null);
  const [page, setPage] = useState<Page | null>(null);
  const [offset, setOffset] = useState(0);
  const [revision, setRevision] = useState(0);
  const [loading, setLoading] = useState(true);
  const [recovering, setRecovering] = useState(false);
  const [pending, setPending] = useState<EvidenceRow | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    setPage(null);
    setError(null);
    setLoading(true);
    invoke<Page>("library_archive_reconciliation", { category, evidence, offset, limit: PAGE_SIZE })
      .then((result) => { if (active) setPage(result); })
      .catch((failure: unknown) => { if (active) setError(String(failure)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [category, evidence, offset, revision]);

  async function chooseExport(format: "json" | "csv") {
    const name = format === "json" ? "4K subscriptions JSON" : "4K subscription entries CSV";
    try {
      const selected = await open({ title: `Select ${name}`, filters: [{ name, extensions: [format] }] });
      if (typeof selected !== "string") return;
      if (format === "json") setSubscriptionsJson(selected);
      else setEntriesCsv(selected);
    } catch (failure) {
      setError(String(failure));
    }
  }

  function show(next: Category) {
    setPending(null);
    setOffset(0);
    setCategory(next);
  }

  function loadExports() {
    const jsonPath = subscriptionsJson.trim();
    if (!jsonPath) return;
    const csvPath = entriesCsv.trim();
    setNotice(null);
    setEvidence({ subscriptions_json: jsonPath, subscription_entries_csv: csvPath || null });
    show(csvPath ? "evidence" : "sources");
  }

  async function recover() {
    if (!pending || recovering || !evidence || pending.subscription_ids.length !== 1 || !pending.item_id || !pending.source_url || !pending.media_path) return;
    setRecovering(true);
    setError(null);
    try {
      const result = await invoke<{ status: "recovered" | "already_linked" }>("library_archive_recover_membership", {
        request: {
          evidence, subscription_id: pending.subscription_ids[0], source_url: pending.source_url,
          media_id: pending.media_id, item_id: pending.item_id, media_path: pending.media_path,
        },
      });
      setNotice(result.status === "recovered" ? `Recovered the subscription link for ${pending.media_id}.` : `The subscription link for ${pending.media_id} already exists.`);
      setPending(null);
      setOffset(0);
      setRevision((value) => value + 1);
      if (result.status === "recovered") onRecovered();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setRecovering(false);
    }
  }

  const frozen = recovering || pending !== null;
  const evidenceChanged = evidence !== null
    && (evidence.subscriptions_json !== subscriptionsJson.trim() || (evidence.subscription_entries_csv ?? "") !== entriesCsv.trim());

  return <section className="archive-reconciliation" aria-label="Archive reconciliation" data-testid="library-archive-reconciliation">
    {page?.root_path && <p className="archive-review-location">Video library root <strong>{page.root_path}</strong></p>}
    <div className="row" aria-label="Archive review" role="group">
      {([["sources", "Unlinked and unmatched sources"], ["duplicates", "Duplicate paths and shared files"], ["evidence", "4K video matches"]] as const).map(([value, name]) =>
        <button key={value} type="button" disabled={frozen} aria-pressed={category === value} onClick={() => show(value)}
          data-agent-action-id={`library.archive-review.${value}`} data-agent-effect-class="read_only">{name}</button>)}
      <button type="button" disabled={frozen || loading} onClick={() => setRevision((value) => value + 1)}
        data-agent-action-id="library.archive-review.refresh" data-agent-effect-class="read_only">Refresh review</button>
    </div>
    <details>
      <summary>4K export files</summary>
      <form className="archive-review-exports" onSubmit={(event) => { event.preventDefault(); loadExports(); }}>
        <label>Subscriptions JSON <input value={subscriptionsJson} onChange={(event) => setSubscriptionsJson(event.currentTarget.value)} disabled={frozen}
          data-agent-action-id="library.archive-review.subscriptions-json" data-agent-effect-class="read_only" data-agent-input-kind="text" /></label>
        <button type="button" disabled={frozen} onClick={() => void chooseExport("json")}>Browse for JSON…</button>
        <label>Subscription entries CSV (optional) <input value={entriesCsv} onChange={(event) => setEntriesCsv(event.currentTarget.value)} disabled={frozen}
          data-agent-action-id="library.archive-review.entries-csv" data-agent-effect-class="read_only" data-agent-input-kind="text" /></label>
        <button type="button" disabled={frozen} onClick={() => void chooseExport("csv")}>Browse for CSV…</button>
        <button type="submit" disabled={frozen || loading || !subscriptionsJson.trim()}
          data-agent-action-id="library.archive-review.read-exports" data-agent-effect-class="read_only">Read exports</button>
        {evidence && <button type="button" disabled={frozen} onClick={() => { setEvidence(null); setSubscriptionsJson(""); setEntriesCsv(""); show("sources"); }}
          data-agent-action-id="library.archive-review.clear-exports" data-agent-effect-class="read_only">Clear exports</button>}
      </form>
      {page?.ignored_entries ? <p>{page.ignored_entries.toLocaleString()} export entries were skipped because they lack a known source, downloaded status or valid video ID.</p> : null}
    </details>
    {pending && <div className="archive-review-confirm" role="group" aria-label="Confirm exact archive link">
      <p>Link video <strong>{pending.media_id}</strong> to <strong>{pending.subscription_title ?? pending.source_url}</strong>?</p>
      <p className="archive-review-location">{pending.media_path}</p>
      <div className="row">
        <button type="button" disabled={recovering} onClick={() => void recover()}>{recovering ? "Verifying link…" : "Confirm link"}</button>
        <button type="button" disabled={recovering} onClick={() => { setPending(null); setError(null); }}
          data-agent-action-id="library.archive-review.cancel-link" data-agent-effect-class="read_only">Cancel</button>
      </div>
    </div>}
    {notice && <p role="status">{notice}</p>}
    {error && <p role="alert">{error}</p>}
    {loading && <p role="status">Reading archive records…</p>}
    {page && page.total === 0 && <p>{category === "evidence" && !page.entries_loaded
      ? "Select the subscriptions JSON and subscription entries CSV to review matches." : "No matching records."}</p>}
    {page && page.rows.length > 0 && <ul className="archive-review-list">
      {page.rows.map((row) => <li key={uniqueRowKey(row)}>
        {row.kind === "source" && <>
          <strong>{row.title || row.source_url || "Unnamed source"}</strong>
          <span>{labels[row.status]}</span>
          <details><summary>Source details</summary>
            {row.source_url && <div>{row.source_url}</div>}
            {row.subscription_ids.length > 0 && <small>Saved source IDs {row.subscription_ids.join(", ")}</small>}
          </details>
        </>}
        {row.kind === "duplicate" && <>
          <strong>{row.item_ids.length} library {row.item_ids.length === 1 ? "record" : "records"} · {row.sources.length} linked {row.sources.length === 1 ? "source" : "sources"}</strong>
          {row.paths.map((path) => <div key={path}>{path}</div>)}
          {row.sources.length > 0 && <div>{row.sources.map(source => source.title || source.service).join(" · ")}</div>}
          <details><summary>Record details</summary>
            <div>Library IDs {row.item_ids.join(", ")}</div>
            <div>Source IDs {row.sources.map(source => source.id).join(", ")}</div>
          </details>
        </>}
        {row.kind === "evidence" && <>
          <strong>{row.subscription_title || row.export_url} · {row.media_path?.split(/[\\/]/).pop() || row.media_id}</strong>
          <span>{labels[row.status]}</span>
          <details><summary>Match details</summary>
            <div>{row.media_id} · {row.export_url}</div>
            {row.media_path && <div>{row.media_path}</div>}
            {row.subscription_ids.length > 0 && <small>Saved source IDs {row.subscription_ids.join(", ")}</small>}
          </details>
          {row.status === "recoverable" && <button type="button" disabled={frozen || evidenceChanged} onClick={() => { setNotice(null); setPending(row); }}
            data-agent-action-id={`library.archive-review.link.${row.subscription_ids[0]}.${row.media_id}`} data-agent-effect-class="read_only">Review exact link</button>}
        </>}
      </li>)}
    </ul>}
    {page && page.total > 0 && <nav className="row" aria-label="Archive review result pages">
      <span role="status">Showing {offset + 1}–{offset + page.rows.length} of {page.total.toLocaleString()}</span>
      <button type="button" disabled={frozen || offset === 0} onClick={() => setOffset((value) => value - PAGE_SIZE)}
        data-agent-action-id="library.archive-review.previous" data-agent-effect-class="read_only">Previous</button>
      <button type="button" disabled={frozen || offset + page.rows.length >= page.total} onClick={() => setOffset((value) => value + PAGE_SIZE)}
        data-agent-action-id="library.archive-review.next" data-agent-effect-class="read_only">Next</button>
    </nav>}
  </section>;
}
