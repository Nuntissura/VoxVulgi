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

export function FileDeletionResults({ receipts, busy = false, onDeletePermanently }: {
  receipts: LibraryFileDeleteReceipt[];
  busy?: boolean;
  onDeletePermanently?: (itemIds: string[]) => void;
}) {
  if (!receipts.length) return null;
  const outcomes = receipts.flatMap((receipt) => receipt.results);
  // Nothing of these was deleted: the operator may ask for a permanent delete as a second choice.
  const onNetwork = outcomes.filter((outcome) => outcome.outcome === "no_recycle_bin").map((outcome) => outcome.item_id);
  return <details className="file-deletion-results" aria-label="Last media deletion results"><summary>Last file deletion: {outcomes.length} recorded outcomes</summary>
    <p>Completed batches stay recorded here even if a later batch fails.</p>
    {onNetwork.length > 0 ? <p role="alert">
      {onNetwork.length} {onNetwork.length === 1 ? "file is" : "files are"} on network storage, which has no Recycle Bin. Nothing of {onNetwork.length === 1 ? "it" : "them"} was deleted.{" "}
      {onDeletePermanently ? <button type="button" disabled={busy} onClick={() => onDeletePermanently(onNetwork)}>Delete permanently instead ({onNetwork.length})</button> : null}
    </p> : null}
    <div role="table" aria-label="All file deletion outcomes">
      <div role="row" className="complete-deletion-row complete-record-header"><span role="columnheader">File</span><span role="columnheader">Outcome</span><span role="columnheader">Details</span></div>
      <VirtualCollection totalCount={outcomes.length} getItem={(index) => outcomes[index]} getItemKey={(outcome, index) => `${outcome.item_id}:${index}`} resetKey={`${receipts.length}:${outcomes.length}`} label="All file deletion outcomes" testId="file-deletion-outcomes" estimateSize={76} renderItem={(outcome) => <div role="row" className="complete-deletion-row"><div role="cell">{outcome.title || outcome.item_id}<small className="subscription-media-path">{outcome.media_path}</small></div><div role="cell">{outcome.outcome === "no_recycle_bin" ? "not deleted" : outcome.outcome}</div><div role="cell">{outcome.message}</div></div>} />
    </div>
  </details>;
}
