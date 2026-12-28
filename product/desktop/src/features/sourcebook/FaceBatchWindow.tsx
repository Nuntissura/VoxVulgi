import { useState } from "react";
import type { BucketChoice } from "./BucketBar";
import { faceReadAction, faceStateLabel } from "./FaceReview";
import { FaceReviewPicture } from "./FaceReviewSearch";
import type { FaceBatchAction, FaceBatchEffect, FaceBatchPage } from "./faceBatchApi";
import { labelOf, type SubjectCatalogState } from "./subjectCatalog";
import { entryById, type TagCatalogState } from "./tagCatalog";

type Catalogs = {
  catalog: TagCatalogState;
  buckets: readonly BucketChoice[];
  subjects: SubjectCatalogState;
};

const outcomes: Record<string, string> = {
  pending: "waiting", committed: "applied", unchanged: "already had the requested state", deferred: "deferred",
  stale: "changed since preview", refused: "left out", failed: "failed", unacknowledged: "reply unconfirmed", undone: "undone",
};

export function outcomeName(state: string): string {
  return outcomes[state] ?? state;
}

function bucketName(buckets: readonly BucketChoice[], id: string | null): string {
  if (!id) return "Unfiled";
  const label = buckets.find(bucket => bucket.id === id)?.label;
  return label ? `${label} (${id})` : id;
}

export function effectName(action: FaceBatchAction, { catalog, buckets }: Catalogs): string {
  if (action.kind === "filing") return `Move to ${bucketName(buckets, action.destination_bucket_id)}`;
  const name = entryById(catalog, action.tag_id)?.name ?? action.tag_id;
  return action.linked ? `Add tag ${name}` : `Remove tag ${name}`;
}

const linkName = {
  hide: "Hide from book",
  add_or_reveal: "Add to or show in book",
  unchanged: "Keep book link",
  restore: "Restore book link",
};

function RowEffect({ effect, scope }: { effect: FaceBatchEffect; scope: Catalogs }) {
  switch (effect.kind) {
    case "refused": return <p>Left out · {effect.reason}</p>;
    case "tag": return <p>{effect.before.linked === effect.linked ? "Tag already in the requested state"
      : effectName({ kind: "tag", linked: effect.linked, tag_id: effect.target.tag_id }, scope)}</p>;
    case "filing": {
      const row = effect.preview.filing;
      return <>
        <p>Home {bucketName(scope.buckets, row.from_bucket)} → {bucketName(scope.buckets, row.to_bucket)}</p>
        {row.links.length > 0 && <ul className="sb-face-reasons" aria-label="Book link effects">
          {row.links.map(({ current, action }) => <li key={current.subject_id}>
            {linkName[action]} {labelOf(scope.subjects, current.subject_id)} · <code>{current.subject_id}</code>
          </li>)}
        </ul>}
      </>;
    }
  }
}

export function FaceBatchWindow({ page, scope, undoItems, toggleUndo, disabled }: {
  page: FaceBatchPage;
  scope: Catalogs;
  undoItems: ReadonlySet<string>;
  toggleUndo: (itemId: string) => void;
  disabled: boolean;
}) {
  const [picked, setPicked] = useState("");
  const displayed = page.items.find(row => row.item_id === picked);
  return <>
    <p>Showing {page.offset + 1}–{page.offset + page.items.length} of {page.total}</p>
    <ul className="sb-face-list" aria-label="Batch pictures">
      {page.items.map((row, index) => {
        const number = page.offset + index + 1;
        const eligible = row.result.state === "committed" && !row.undo;
        return <li key={row.item_id} data-testid="sb-face-batch-item">
          <div className="sb-face-toolbar">
            <strong>Picture {number}</strong>
            <code>{row.item_id}</code>
            <button type="button" aria-pressed={picked === row.item_id} {...faceReadAction(`batch-inspect.${number}`)}
              disabled={disabled || row.effect.kind === "refused"}
              onClick={() => setPicked(picked === row.item_id ? "" : row.item_id)}>Inspect original</button>
            {eligible && <button type="button" aria-pressed={undoItems.has(row.item_id)}
              {...faceReadAction(`batch-undo-pick.${number}`)} disabled={disabled}
              onClick={() => toggleUndo(row.item_id)}>Select to undo</button>}
          </div>
          <p><strong>{faceStateLabel(row.state)}</strong> · {row.reason}</p>
          <RowEffect effect={row.effect} scope={scope} />
          {(page.operation_id || row.result.state !== "pending") && <p>
            {row.result.state === "committed" ? "Applied" : `Apply ${outcomeName(row.result.state)}`}{row.result.reason && ` · ${row.result.reason}`}
            {row.result.operation_id && <> · <code>{row.result.operation_id}</code></>}
          </p>}
          {row.undo && <p>{row.undo.state === "undone" ? "Undone" : `Undo ${outcomeName(row.undo.state)}`}{row.undo.reason && ` · ${row.undo.reason}`}
            {row.undo.operation_id && <> · <code>{row.undo.operation_id}</code></>}</p>}
          {displayed === row && <FaceReviewPicture key={row.item_id} item={row} reviewOnly />}
        </li>;
      })}
    </ul>
  </>;
}
