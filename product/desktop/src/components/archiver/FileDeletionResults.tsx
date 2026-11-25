import { VirtualCollection } from "../VirtualCollection";
import "./CompleteRecordLists.css";
import "./ArchiverWorkspace.css";

export type LibraryFileDeleteReceipt = {
  mode: "trash" | "permanent";
  requested: number;
  deleted: number;
  already_deleted: number;
  failed: number;
  results: { item_id: string; title: string | null; media_path: string | null; outcome: string; message: string }[];
};

export function FileDeletionResults({ receipts }: { receipts: LibraryFileDeleteReceipt[] }) {
  if (!receipts.length) return null;
  const outcomes = receipts.flatMap((receipt) => receipt.results);
  const notConfirmed = outcomes.filter((outcome) => outcome.outcome === "network_delete_not_confirmed").length;
  return <details className="file-deletion-results" aria-label="Last media deletion results"><summary>Last file deletion: {outcomes.length} recorded outcomes</summary>
    <p>Completed batches stay recorded here even if a later batch fails.</p>
    {notConfirmed > 0 ? <p role="alert">{notConfirmed} {notConfirmed === 1 ? "file was" : "files were"} found on network storage only while deleting and {notConfirmed === 1 ? "was" : "were"} not deleted. They are asked about again; without that answer they stay.</p> : null}
    <div role="table" aria-label="All file deletion outcomes">
      <div role="row" className="complete-deletion-row complete-record-header"><span role="columnheader">File</span><span role="columnheader">Outcome</span><span role="columnheader">Details</span></div>
      <VirtualCollection totalCount={outcomes.length} getItem={(index) => outcomes[index]} getItemKey={(outcome, index) => `${outcome.item_id}:${index}`} resetKey={`${receipts.length}:${outcomes.length}`} label="All file deletion outcomes" testId="file-deletion-outcomes" estimateSize={76} renderItem={(outcome) => <div role="row" className="complete-deletion-row"><div role="cell">{outcome.title || outcome.item_id}<small className="subscription-media-path">{outcome.media_path}</small></div><div role="cell">{["network_delete_not_confirmed", "storage_location_unknown"].includes(outcome.outcome) ? "not deleted" : outcome.outcome}</div><div role="cell">{outcome.message}</div></div>} />
    </div>
  </details>;
}
