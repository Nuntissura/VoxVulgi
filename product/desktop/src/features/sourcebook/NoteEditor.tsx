import { useCallback, useEffect, useId, useRef, useState } from "react";
import { SB_IDS } from "./galleryModel";
import { readSourcebookItem, readSubject, saveNote, saveSubjectNote, toSourcebookError } from "./sourcebookApi";

/** Saves run 1,000 ms after the last keystroke (WP-0359 lead decision notes). */
export const NOTE_SAVE_DELAY_MS = 1_000;

export type NotePhase = "loading" | "load_error" | "ready" | "dirty" | "saving" | "saved" | "conflict" | "error";

type Live = {
  text: string;
  /** The text the store holds at `rev`. */
  saved: string;
  rev: number;
  /** The text of the save queued or in flight; a trigger with the same text saves nothing more. */
  queued: string | null;
  loaded: boolean;
  conflict: boolean;
};

/** Where a note lives (WP-0361 decision subject-model: notes on subjects through the same note.text kind). */
type NoteStore = {
  key: string;
  load: () => Promise<{ text: string; rev: number } | null>;
  save: (text: string, rev: number) => Promise<{ rev: number }>;
};

/**
 * The note editing state shared by the item note (viewer) and the subject note (subject page): saves on a 1 s
 * pause, on blur, on Save, and on unmount (which flushes). "Saved" shows only after the store's receipt; a stale
 * revision shows "Changed elsewhere" and keeps the typed text.
 */
function useNoteDraft(store: NoteStore, outsideNow: { onSaved: (hasNote: boolean) => void; onLostSave: (message: string) => void; title: string }) {
  const [text, setText] = useState("");
  const [phase, setPhase] = useState<NotePhase>("loading");
  const [message, setMessage] = useState("");
  const [undoText, setUndoText] = useState<string | null>(null);
  const mounted = useRef(false);
  const live = useRef<Live>({ text: "", saved: "", rev: 0, queued: null, loaded: false, conflict: false });
  const chain = useRef<Promise<void>>(Promise.resolve());
  const timer = useRef<number | null>(null);
  const outside = useRef(outsideNow);
  outside.current = outsideNow;
  const io = useRef(store);
  io.current = store;

  const stopTimer = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  };

  const load = useCallback(async () => {
    const state = live.current;
    state.loaded = false;
    try {
      const note = await io.current.load();
      if (!mounted.current) return;
      state.text = state.saved = note?.text ?? "";
      state.rev = note?.rev ?? 0;
      state.queued = null;
      state.conflict = false;
      state.loaded = true;
      setText(state.text);
      setMessage("");
      setPhase("ready");
    } catch (error) {
      if (!mounted.current) return;
      setMessage(toSourcebookError(error).message);
      setPhase("load_error");
    }
  }, [store.key]);

  const requestSave = useCallback(() => {
    stopTimer();
    const state = live.current;
    if (!state.loaded || state.conflict) return;
    const target = state.text;
    if (target === (state.queued ?? state.saved)) return;
    state.queued = target;
    const save = io.current.save;
    const run = async () => {
      if (mounted.current) { setPhase("saving"); setMessage(""); }
      try {
        const receipt = await save(target, state.rev);
        const previous = state.saved;
        state.rev = receipt.rev;
        state.saved = target;
        if (state.queued === target) state.queued = null;
        outside.current.onSaved(target !== "");
        if (mounted.current) {
          setUndoText(previous);
          setPhase(state.text === target ? "saved" : "dirty");
        }
      } catch (error) {
        const failure = toSourcebookError(error);
        if (state.queued === target) state.queued = null;
        if (failure.code === "REV_CONFLICT") {
          state.conflict = true;
          if (mounted.current) setPhase("conflict");
          else outside.current.onLostSave(`The note for "${outside.current.title}" changed elsewhere, so your text was not saved.`);
        } else if (mounted.current) {
          setMessage(failure.message);
          setPhase("error");
        } else {
          outside.current.onLostSave(`The note for "${outside.current.title}" was not saved: ${failure.message}`);
        }
      }
    };
    chain.current = chain.current.then(run, run);
  }, [store.key]);

  useEffect(() => {
    mounted.current = true;
    void load();
    return () => {
      mounted.current = false;
      const state = live.current;
      if (state.conflict && state.text !== state.saved) {
        stopTimer();
        outside.current.onLostSave(`The note for "${outside.current.title}" changed elsewhere, so your text was not saved.`);
        return;
      }
      requestSave();
    };
  }, [load, requestSave]);

  function edit(value: string) {
    const state = live.current;
    state.text = value;
    setText(value);
    if (state.conflict) return;
    setPhase("dirty");
    stopTimer();
    timer.current = window.setTimeout(requestSave, NOTE_SAVE_DELAY_MS);
  }

  function undo() {
    if (undoText === null) return;
    live.current.text = undoText;
    setText(undoText);
    requestSave();
  }

  function reload() {
    stopTimer();
    setPhase("loading");
    void load();
  }

  const label = phase === "loading" ? "Loading note…" : phase === "saving" ? "Saving…" : phase === "saved" ? "Saved" : phase === "conflict" ? "Changed elsewhere" : "";
  const blocked = phase === "loading" || phase === "load_error";
  return { text, phase, message, undoText, label, blocked, edit, undo, reload, requestSave };
}

/**
 * The note under the item in the viewer. One note per library item; saves on a 1 s pause, on blur, on Save,
 * and on leaving the item (moving or closing the viewer unmounts the editor, which flushes). "Saved" shows only
 * after the store's receipt; a stale revision shows "Changed elsewhere" and keeps the typed text.
 */
export function NoteEditor({ itemId, title, onSaved, onLostSave }: {
  itemId: string;
  title: string;
  onSaved: (itemId: string, hasNote: boolean) => void;
  /** A save that failed after the editor closed (the viewer moved on or closed). */
  onLostSave: (message: string) => void;
}) {
  const fieldId = useId();
  const store: NoteStore = {
    key: `item:${itemId}`,
    load: async () => (await readSourcebookItem(itemId)).note,
    save: (text, rev) => saveNote(itemId, text, rev),
  };
  const { text, phase, message, undoText, label, blocked, edit, undo, reload, requestSave } = useNoteDraft(store, { onSaved: (hasNote) => onSaved(itemId, hasNote), onLostSave, title });
  return <div className={`sb-note sb-note-${phase}`} data-testid="sb-viewer-note-box" data-note-state={phase}>
    <div className="sb-note-head">
      <label htmlFor={fieldId}>Note</label>
      <span className="sb-savestate" role="status" data-testid="sb-viewer-note-state">{label}</span>
      {phase === "conflict" ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.viewerNoteReload} data-agent-effect-class="read_only" onClick={reload}>Reload</button> : null}
      {phase === "error" || phase === "load_error" ? <span className="sb-saveerror" role="alert">{phase === "load_error" ? `Could not load the note: ${message}` : message}</span> : null}
    </div>
    <textarea
      id={fieldId}
      className="sb-note-text"
      aria-label="Note"
      rows={3}
      value={text}
      disabled={blocked}
      placeholder={blocked ? "" : "Write a note about this item"}
      data-agent-action-id={SB_IDS.viewerNote}
      data-agent-effect-class="reversible_state_change"
      data-agent-input-kind="text"
      onChange={(event) => edit(event.currentTarget.value)}
      onBlur={requestSave}
    />
    <div className="sb-note-actions">
      <button type="button" className="sb-btn-small" disabled={blocked || phase === "conflict"} data-agent-action-id={SB_IDS.viewerNoteSave} data-agent-effect-class="reversible_state_change" onClick={requestSave}>Save</button>
      {undoText !== null ? <button type="button" className="sb-btn-small" disabled={phase === "saving" || phase === "conflict"} data-agent-action-id={SB_IDS.viewerNoteUndo} data-agent-effect-class="reversible_state_change" onClick={undo}>Undo</button> : null}
    </div>
  </div>;
}

/**
 * WP-0361: the note on a subject (VV-0361-POLICY-021), on the subject page, with the same saving rules. It starts
 * from the note subject.get answered (`initial`) and reads subject.get again only on Reload.
 */
export function SubjectNoteEditor({ subjectId, name, initial, onLostSave }: {
  subjectId: string;
  name: string;
  initial: { text: string; rev: number } | null;
  onLostSave: (message: string) => void;
}) {
  const fieldId = useId();
  const first = useRef<{ text: string; rev: number } | null | undefined>(initial);
  const store: NoteStore = {
    key: `subject:${subjectId}`,
    load: async () => {
      if (first.current !== undefined) { const note = first.current; first.current = undefined; return note; }
      return (await readSubject(subjectId)).note;
    },
    save: (text, rev) => saveSubjectNote(subjectId, text, rev),
  };
  const { text, phase, message, undoText, label, blocked, edit, undo, reload, requestSave } = useNoteDraft(store, { onSaved: () => undefined, onLostSave, title: name });
  return <div className={`sb-note sb-subject-note sb-note-${phase}`} data-testid="sb-subject-note-box" data-note-state={phase}>
    <div className="sb-note-head">
      <label htmlFor={fieldId}>Note</label>
      <span className="sb-savestate" role="status" data-testid="sb-subject-note-state">{label}</span>
      {phase === "conflict" ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.subjectNoteReload} data-agent-effect-class="read_only" onClick={reload}>Reload</button> : null}
      {phase === "error" || phase === "load_error" ? <span className="sb-saveerror" role="alert">{phase === "load_error" ? `Could not load the note: ${message}` : message}</span> : null}
    </div>
    <textarea
      id={fieldId}
      className="sb-note-text"
      aria-label="Note on this subject"
      rows={2}
      value={text}
      disabled={blocked}
      placeholder={blocked ? "" : "Write a note about this subject"}
      data-agent-action-id={SB_IDS.subjectNote}
      data-agent-effect-class="reversible_state_change"
      data-agent-input-kind="text"
      onChange={(event) => edit(event.currentTarget.value)}
      onBlur={requestSave}
    />
    <div className="sb-note-actions">
      <button type="button" className="sb-btn-small" disabled={blocked || phase === "conflict"} data-agent-action-id={SB_IDS.subjectNoteSave} data-agent-effect-class="reversible_state_change" onClick={requestSave}>Save</button>
      {undoText !== null ? <button type="button" className="sb-btn-small" disabled={phase === "saving" || phase === "conflict"} data-agent-action-id={SB_IDS.subjectNoteUndo} data-agent-effect-class="reversible_state_change" onClick={undo}>Undo</button> : null}
    </div>
  </div>;
}
