import { useEffect, useRef } from "react";
import "./InWindowQuestion.css";

export type WindowQuestion = import("../lib/libraryDeleteQuestion").LibraryDeleteQuestion;

/** A question inside the window; nothing pops up. Only the operator's own click confirms it. */
export function InWindowQuestion({ pending, onAnswer }: { pending: WindowQuestion | null; onAnswer: (accepted: boolean) => void }) {
  const cancel = useRef<HTMLButtonElement | null>(null);
  useEffect(() => { if (pending) cancel.current?.focus({ preventScroll: true }); }, [pending]);
  if (!pending) return null;
  return <div role="alertdialog" aria-modal="false" aria-labelledby="in-window-question-title" aria-describedby="in-window-question-text" className="in-window-question" data-testid="in-window-question"
    onKeyDown={(event) => { if (event.key === "Escape") onAnswer(false); }}>
    <h3 id="in-window-question-title">{pending.title}</h3>
    <p id="in-window-question-text" role="alert">{pending.question}</p>
    {pending.files && <div className="delete-file-preview">
      {pending.files.map(file => <div key={file.path_key}>
        <strong>{file.storage === "network" ? "NAS · permanent" : file.storage === "unknown" ? "Skipped" : "Local"}</strong> {file.path}
        {file.subscriptions.length > 0 && <div>{file.subscriptions.map(source => source.name || source.id).join(" · ")}</div>}
        {file.possible_duplicate_paths.length > 0 && <details><summary>Other copies left in place ({file.possible_duplicate_paths.length})</summary>
          {file.possible_duplicate_paths.map(path => <div key={path}>{path}</div>)}</details>}
      </div>)}
    </div>}
    <div className="row">
      <button ref={cancel} type="button" data-agent-action-id="library.delete-question.cancel" data-agent-effect-class="read_only" onClick={() => onAnswer(false)}>Cancel</button>
      <button type="button" onClick={() => onAnswer(true)}>{pending.okLabel}</button>
    </div>
  </div>;
}
