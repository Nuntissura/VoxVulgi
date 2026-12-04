import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { copyPathToClipboard, openPathBestEffort } from "../../lib/pathOpener";
import type { GalleryRequest } from "./galleryCollection";
import { SB_IDS, groupDigits } from "./galleryModel";
import {
  FACIAL_MAX_PICTURES,
  RUN_POLL_MS,
  cancelRun,
  makeFacialFolder,
  pollRun,
  previewFacial,
  runErrorCode,
  runErrorText,
  toSourcebookError,
  type FacialInput,
  type FacialPreviewAnswer,
  type FacialReport,
  type RunPoll,
  type RunStatus,
} from "./sourcebookApi";

/**
 * WP-0364 "Send to Facial…" (VV-0364-POLICY-020 to 023; lead decisions facial-input, ui): the button sits in
 * the gallery toolbar and opens one status line under it. The pictures are the view's canonical set walked by
 * the backend to its end (sourcebook.facial.preview / .make), never the rows on screen.
 */
export const FACIAL_HIDDEN_TEXT = "Send to Facial… is off in the Hidden view: Hidden pictures are not sent to Facial.";

export type FacialStep =
  | { step: "idle" }
  | { step: "counting" }
  | { step: "empty" }
  | { step: "over"; preview: FacialPreviewAnswer }
  | { step: "confirm"; preview: FacialPreviewAnswer; input: FacialInput }
  | { step: "placing"; runId: string; pictures: number; status: RunStatus<FacialReport> | null }
  | { step: "ready"; report: FacialReport }
  | { step: "stopped"; status: RunStatus<FacialReport> }
  | { step: "error"; message: string; code?: string };

const n = groupDigits;

/**
 * The view as sourcebook.facial.* takes it, with its tag and album filters (WP-0360 decision facial; an album
 * is sent as a set) and its Subject or source filter (VV-0361-POLICY-038); null for Hidden (refused) and Videos
 * (no pictures).
 */
export function facialInput(request: GalleryRequest): FacialInput | null {
  if (request.view === "hidden" || request.view === "videos") return null;
  return {
    view: request.view,
    query: request.query,
    favourite_ids: request.view === "favourites" ? [...request.favourite_ids] : [],
    tag_ids: [...(request.tag_ids ?? [])],
    album_id: request.album_id ?? null,
    subject_id: request.subject_id ?? null,
    source_key: request.source_key ?? null,
  };
}

export function readyText(report: FacialReport): { head: string; extra: string } {
  const extra = [
    report.already ? `already there: ${n(report.already)}` : "",
    report.same_picture_twice ? `the same picture twice: ${n(report.same_picture_twice)}` : "",
    report.conflicts ? `names holding other bytes, left as they are: ${n(report.conflicts)}` : "",
    report.removed_since ? `removed from the folder since the last send, not put back: ${n(report.removed_since)}` : "",
    report.unreadable ? `could not be read: ${n(report.unreadable)}` : "",
    report.videos_left_out ? `videos left out: ${n(report.videos_left_out)}` : "",
  ].filter(Boolean).join("; ");
  return { head: `Facial folder ready: ${n(report.pictures)} pictures (${n(report.linked)} linked, ${n(report.copied)} copied).`, extra };
}

export function useFacialFolder(request: GalleryRequest, pollMs = RUN_POLL_MS) {
  const [state, setState] = useState<FacialStep>({ step: "idle" });
  const [note, setNote] = useState("");
  const poll = useRef<RunPoll<FacialReport> | null>(null);
  const viewKey = JSON.stringify(request);

  useEffect(() => () => poll.current?.stop(), []);
  // Another view is another set: a question or result of the old view goes away; a running placement stays.
  useEffect(() => {
    setNote("");
    setState((current) => (current.step === "placing" ? current : { step: "idle" }));
  }, [viewKey]);

  const begin = useCallback(async () => {
    setNote("");
    const input = facialInput(request);
    if (!input) { setState({ step: "empty" }); return; }
    setState({ step: "counting" });
    try {
      const preview = await previewFacial(input);
      if (preview.over_limit || preview.pictures > FACIAL_MAX_PICTURES) setState({ step: "over", preview });
      else if (preview.pictures === 0) setState({ step: "empty" });
      else setState({ step: "confirm", preview, input });
    } catch (error) {
      const failure = toSourcebookError(error);
      setState({ step: "error", message: failure.message, code: failure.code });
    }
  }, [viewKey]);

  const make = useCallback(async () => {
    if (state.step !== "confirm") return;
    const pictures = state.preview.pictures;
    try {
      const { run_id: runId } = await makeFacialFolder(state.input);
      setState({ step: "placing", runId, pictures, status: null });
      poll.current = pollRun<FacialReport>(runId, {
        onUpdate: (status) => {
          if (status.state === "running") setState({ step: "placing", runId, pictures, status });
          else if (status.state === "done" && status.report) setState({ step: "ready", report: status.report });
          else if (status.state === "cancelled") setState({ step: "stopped", status });
          else setState({ step: "error", message: runErrorText(status.error, "The Facial folder could not be made."), code: runErrorCode(status.error) });
        },
        onError: (error) => setState({ step: "error", message: `Could not read the Facial folder run: ${error.message}`, code: error.code }),
      }, { intervalMs: pollMs, view: "gallery" });
    } catch (error) {
      const failure = toSourcebookError(error);
      setState({ step: "error", message: failure.message, code: failure.code });
    }
  }, [state, pollMs]);

  const cancel = useCallback(() => {
    setNote("");
    if (state.step === "placing") {
      void cancelRun(state.runId, "gallery").catch((error) => setNote(toSourcebookError(error).message));
      return;
    }
    setState({ step: "idle" });
  }, [state]);

  const copyPath = useCallback(async () => {
    if (state.step !== "ready") return;
    setNote((await copyPathToClipboard(state.report.folder_path)) ? "Path copied." : "Could not copy the path; select it and copy it by hand.");
  }, [state]);

  const openFolder = useCallback(() => {
    if (state.step !== "ready") return;
    openPathBestEffort(state.report.folder_path).catch((error) => setNote(`Could not open the folder: ${error instanceof Error ? error.message : String(error)}`));
  }, [state]);

  return { state, note, hidden: request.view === "hidden", begin, make, cancel, copyPath, openFolder };
}

export type FacialFolder = ReturnType<typeof useFacialFolder>;

/** The toolbar button; disabled in Hidden and while the line is counting or placing. */
export function SendToFacialButton({ facial }: { facial: FacialFolder }) {
  const busy = facial.state.step === "counting" || facial.state.step === "placing";
  return <button
    type="button"
    data-agent-action-id={SB_IDS.facial}
    data-agent-effect-class="read_only"
    disabled={facial.hidden || busy}
    title={facial.hidden ? "Hidden pictures are not sent to Facial" : undefined}
    onClick={() => void facial.begin()}
  >Send to Facial…</button>;
}

/** The one status line under the toolbar. */
export function FacialFolderBar({ facial }: { facial: FacialFolder }) {
  const { state, note } = facial;
  const close = (label: string) => <button type="button" data-agent-action-id={SB_IDS.facialCancel} data-agent-effect-class="read_only" onClick={facial.cancel}>{label}</button>;
  let body: ReactNode = null;
  switch (state.step) {
    case "idle":
      if (facial.hidden) body = <span className="sb-muted">{FACIAL_HIDDEN_TEXT}</span>;
      break;
    case "counting":
      body = <span>Counting the pictures of this view…</span>;
      break;
    case "empty":
      body = <><span>There are no pictures in this view.</span>{close("Close")}</>;
      break;
    case "over":
      body = <><span className="sb-say sb-say-warn">This view has <strong>{n(state.preview.pictures)}</strong> pictures; Facial takes at most {n(FACIAL_MAX_PICTURES)}. Narrow the view with Find or Favourites.</span>{close("Close")}</>;
      break;
    case "confirm":
      body = <>
        <span>Make a Facial folder with the <strong>{n(state.preview.pictures)}</strong> pictures of this view? Videos are left out.</span>
        <button type="button" className="btn-primary" data-agent-action-id={SB_IDS.facialMake} data-agent-effect-class="reversible_state_change" onClick={() => void facial.make()}>Make folder</button>
        {close("Cancel")}
        <span className="sb-muted">Every picture of the view is sent, not only the ones on screen{state.preview.need_hashing ? `; ${n(state.preview.need_hashing)} get their scrape id first` : ""}.</span>
      </>;
      break;
    case "placing": {
      const progress = state.status?.progress;
      const total = progress?.total || state.pictures;
      const done = progress?.done ?? 0;
      const hashing = /hash/i.test(state.status?.phase ?? progress?.phase ?? "");
      body = <>
        <span>{hashing ? "Getting scrape ids" : "Placing"} <strong>{n(done)} of {n(total)}</strong>…</span>
        <span className="sb-progress" aria-hidden="true"><span style={{ width: `${total ? Math.min(100, Math.round((done / total) * 100)) : 0}%` }} /></span>
        {close("Cancel")}
      </>;
      break;
    }
    case "ready": {
      const text = readyText(state.report);
      body = <>
        <span>{text.head}</span>
        <button type="button" onClick={facial.openFolder}>Open folder</button>
        <button type="button" data-agent-action-id={SB_IDS.facialCopyPath} data-agent-effect-class="read_only" onClick={() => void facial.copyPath()}>Copy path</button>
        {close("Close")}
        <span className="sb-pathbox sb-wide" data-testid="sb-gallery-facial-path">{state.report.folder_path}</span>
        {text.extra ? <span className="sb-muted">{text.extra}.</span> : null}
      </>;
      break;
    }
    case "stopped": {
      const progress = state.status.progress;
      body = <><span className="sb-say sb-say-warn">Facial folder stopped{progress ? ` after ${n(progress.done)} of ${n(progress.total)}` : ""}. What is placed stays; Send to Facial… again completes it.</span>{close("Close")}</>;
      break;
    }
    case "error":
      body = <><span className="sb-say sb-say-stop">{state.message}</span>{close("Close")}</>;
      break;
  }
  if (body === null && !note) return null;
  return <div className="sb-facial-line" role="status" data-testid="sb-gallery-facial-line" data-facial-state={state.step} data-error-code={state.step === "error" ? state.code : undefined}>
    {body}
    {note ? <span className="sb-muted">{note}</span> : null}
  </div>;
}
