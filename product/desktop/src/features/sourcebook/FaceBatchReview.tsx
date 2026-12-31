import { useLayoutEffect, useRef, useState } from "react";
import type { BucketChoice } from "./BucketBar";
import { FaceBatchDraftForm } from "./FaceBatchDraftForm";
import { FaceBatchWindow, effectName, outcomeName } from "./FaceBatchWindow";
import { faceReadAction } from "./FaceReview";
import {
  confirmFaceBatch, FACE_BATCH_PAGE_SIZE, pageFaceBatch, previewFaceBatch, statusFaceBatch, undoFaceBatch,
  type FaceBatchDraft, type FaceBatchPage,
} from "./faceBatchApi";
import { MAX_SELECTION, newOperationId, toSourcebookError } from "./sourcebookApi";
import type { SubjectCatalogState } from "./subjectCatalog";
import type { TagCatalogState } from "./tagCatalog";

type UndoDraft = { itemIds: string[]; operationId?: string };
function pendingUndo(page: FaceBatchPage): UndoDraft | undefined {
  const pending = page.undo_resume;
  return pending ? { itemIds: pending.item_ids, operationId: pending.operation_id } : undefined;
}

export function FaceBatchReview({ itemIds, catalog, buckets, subjects, selectionChanged, otherRun, onChanged, close, visible = true }: {
  itemIds: readonly string[];
  catalog: TagCatalogState;
  buckets: readonly BucketChoice[];
  subjects: SubjectCatalogState;
  selectionChanged: boolean;
  otherRun: boolean;
  onChanged: () => void;
  close: () => void;
  visible?: boolean;
}) {
  const [page, setPage] = useState<FaceBatchPage>();
  const [personLabel, setPersonLabel] = useState("");
  const [savedId, setSavedId] = useState("");
  const [work, setWork] = useState("");
  const [error, setError] = useState("");
  const [confirmId, setConfirmId] = useState("");
  const [undoItems, setUndoItems] = useState<ReadonlySet<string>>(() => new Set());
  const [undoDraft, setUndoDraft] = useState<UndoDraft>();
  const [undoReceipt, setUndoReceipt] = useState("");
  const running = useRef(false);
  const panelRef = useRef<HTMLElement>(null);
  const previewId = page?.preview_id;
  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (!visible || !panel) return;
    panel.scrollTop = 0;
    const gallery = panel.parentElement;
    if (!gallery?.classList.contains("sb-panel") || gallery.scrollHeight <= gallery.clientHeight) return;
    const preview = panel.getBoundingClientRect();
    const viewport = gallery.getBoundingClientRect();
    if (preview.top < viewport.top || preview.bottom > viewport.bottom) {
      gallery.scrollTop += preview.top - viewport.top;
    }
  }, [visible, previewId]);
  const scope = { catalog, buckets, subjects };
  const draftReady = itemIds.length > 0 && itemIds.length <= MAX_SELECTION;

  async function run(label: string, operation: () => Promise<FaceBatchPage>, accept: (result: FaceBatchPage) => void) {
    if (running.current) return;
    running.current = true;
    setWork(label);
    setError("");
    try {
      accept(await operation());
    } catch (reason) {
      setError(toSourcebookError(reason).message);
    } finally {
      running.current = false;
      setWork("");
    }
  }

  function checkPage(result: FaceBatchPage, prior: FaceBatchPage) {
    if (result.preview_id !== prior.preview_id || result.manifest_revision !== prior.manifest_revision || result.total !== prior.total) {
      throw new Error("The returned page did not match this frozen batch.");
    }
  }

  function preview(draft: FaceBatchDraft, targetLabel: string) {
    void run("Freezing selection…", () => previewFaceBatch(itemIds, draft), result => {
      if (result.total !== itemIds.length || result.offset !== 0 || result.target_person_id !== draft.target_person_id
        || result.items.length !== Math.min(itemIds.length, FACE_BATCH_PAGE_SIZE)
        || result.items.some((row, i) => row.item_id !== itemIds[i])) {
        throw new Error("The preview did not match the selected pictures.");
      }
      setPersonLabel(targetLabel);
      setPage(result);
    });
  }

  function openSaved() {
    const id = savedId.trim().toLowerCase();
    if (!id) return;
    void run("Reading saved batch…", () => statusFaceBatch(id), result => {
      if (result.preview_id !== id) throw new Error("The result did not match this batch ID.");
      setPage(result);
      setUndoDraft(pendingUndo(result));
    });
  }

  function move(offset: number, status: boolean) {
    if (!page) return;
    const read = status ? statusFaceBatch : pageFaceBatch;
    void run("Reading batch…", () => read(page.preview_id, offset), result => {
      checkPage(result, page);
      if (result.offset !== offset) throw new Error("The result did not match this batch page.");
      setPage(result);
      if (result.undo_resume) setUndoDraft(pendingUndo(result));
    });
  }

  function applyBatch() {
    if (!page || otherRun || page.progress.resumable === 0 || running.current) return;
    const operationId = page.operation_id || confirmId || newOperationId();
    setConfirmId(operationId);
    void run("Applying batch window…", () => confirmFaceBatch(page.preview_id, operationId), result => {
      checkPage(result, page);
      if (result.operation_id !== operationId) throw new Error("The result did not match this operation ID.");
      setPage(result);
      onChanged();
    });
  }

  function toggleUndo(itemId: string) {
    setUndoItems(current => {
      const next = new Set(current);
      if (!next.delete(itemId)) next.add(itemId);
      return next;
    });
  }

  function undo() {
    if (!page || !undoDraft || otherRun || running.current) return;
    const operationId = undoDraft.operationId || newOperationId();
    const retained = { itemIds: undoDraft.itemIds, operationId };
    setUndoDraft(retained);
    void run("Undoing selected effects…", () => undoFaceBatch(page.preview_id, retained.itemIds, operationId), result => {
      checkPage(result, page);
      if (result.undo_operation_id !== operationId) throw new Error("The result did not match this undo operation ID.");
      setPage(result);
      setUndoReceipt(operationId);
      onChanged();
      if (result.undo_resumable === 0) {
        setUndoItems(new Set());
        setUndoDraft(undefined);
      }
    });
  }

  const next = page?.next_offset;
  const disabled = !!work || otherRun;
  return <section ref={panelRef} className="sb-face-section sb-face-search sb-face-batch" aria-label="Facial batch review" data-testid="sb-face-batch-panel"
    data-agent-scroll-region="true" aria-busy={!!work} hidden={!visible}>
    <div className="sb-face-toolbar">
      <strong>Facial batch review</strong>
      {page ? <span>{page.total} pictures in this batch</span> : draftReady ? <span>{itemIds.length} selected</span> : null}
      <button type="button" disabled={!!work} {...faceReadAction("batch-close")} onClick={close}>Close batch review</button>
    </div>
    {error && <p role="alert">{error}</p>}
    {work && <p role="status">{work}</p>}
    {otherRun && <p role="status">Wait for the other Gallery operation to finish.</p>}
    {page ? <>
      <p>{effectName(page.action, scope)} · Target Person {personLabel || <code>{page.target_person_id}</code>}</p>
      <p>Batch ID <code data-testid="sb-face-batch-id">{page.preview_id}</code>
        {(page.operation_id || confirmId) && <> · Operation <code data-testid="sb-face-batch-operation">{page.operation_id || confirmId}</code></>}
      </p>
      {undoReceipt && <p data-testid="sb-face-batch-undo-receipt">Undo request <code>{undoReceipt}</code></p>}
      <p role="status" data-testid="sb-face-batch-progress">
        {page.progress.committed} of {page.total} applied
        {Object.entries(page.progress).filter(([state, count]) => state !== "committed" && state !== "resumable" && count > 0)
          .map(([state, count]) => ` · ${count} ${outcomeName(state)}`).join("")}
      </p>
      <div className="sb-face-toolbar">
        <button type="button" disabled={!!work || !!undoDraft || page.offset === 0} {...faceReadAction("batch-previous")}
          onClick={() => move(Math.max(0, page.offset - FACE_BATCH_PAGE_SIZE), false)}>Previous page</button>
        <button type="button" disabled={!!work || !!undoDraft || next === null || next === undefined} {...faceReadAction("batch-next")}
          onClick={() => { if (next !== null && next !== undefined) move(next, false); }}>Next page</button>
        <button type="button" disabled={!!work} {...faceReadAction("batch-status")} onClick={() => move(page.offset, true)}>Refresh status</button>
        {page.progress.resumable > 0 && <button type="button" className="btn-primary" disabled={disabled || !!undoDraft}
          onClick={applyBatch}>{page.operation_id || confirmId ? "Resume batch" : "Confirm batch"}</button>}
        {page.operation_id && <button type="button" disabled={disabled || !!undoDraft || !undoItems.size}
          {...faceReadAction("batch-preview-undo")} onClick={() => setUndoDraft({ itemIds: [...undoItems] })}>
          Review undo ({undoItems.size})
        </button>}
      </div>
      {undoDraft && <div className="sb-face-preview" aria-label="Review selected undo">
        <strong>Undo {undoDraft.itemIds.length} selected {page.action.kind === "tag" ? "tag changes" : "filing changes"}</strong>
        <ul className="sb-face-list">{undoDraft.itemIds.map(id => <li key={id}>{id}</li>)}</ul>
        <div className="sb-face-toolbar">
          <button type="button" className="btn-primary" disabled={disabled} onClick={undo}>{undoDraft.operationId ? "Retry undo" : "Confirm undo"}</button>
          {!undoDraft.operationId && <button type="button" disabled={!!work}
            {...faceReadAction("batch-cancel-undo")} onClick={() => setUndoDraft(undefined)}>Cancel undo</button>}
        </div>
      </div>}
      <FaceBatchWindow page={page} scope={scope} undoItems={undoItems} toggleUndo={toggleUndo} disabled={disabled || !!undoDraft} />
    </> : <>
      {selectionChanged && <p role="status">Gallery selection changed. The new preview will use the original selection.</p>}
      {draftReady ? <>
        <p>Face proposals are review evidence. The preview shows the selected tag or filing effects.</p>
        <FaceBatchDraftForm {...scope} disabled={disabled} onPreview={preview} />
      </> : <p>Select Gallery pictures to start a new batch, or open a saved batch by ID.</p>}
      <form className="sb-face-toolbar" onSubmit={event => { event.preventDefault(); if (!work) openSaved(); }}>
        <label className="sb-inline">Saved batch ID
          <input type="text" maxLength={36} value={savedId} disabled={!!work}
            {...faceReadAction("batch-saved-id")} data-agent-input-kind="text" onChange={event => setSavedId(event.currentTarget.value)} />
        </label>
        <button type="submit" disabled={!!work || !savedId.trim()} {...faceReadAction("batch-reopen")}>Open saved batch</button>
      </form>
    </>}
  </section>;
}
