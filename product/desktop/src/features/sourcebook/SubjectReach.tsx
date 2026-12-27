import { useEffect, useRef, useState } from "react";
import { SB_IDS, idFor } from "./galleryModel";
import { RUN_POLL_MS, type SubjectSource } from "./sourcebookApi";
import {
  SOURCE_WORDS,
  depthServiceWord,
  followColourRun,
  groupLineText,
  handleOf,
  outOfReachLine,
  readLineText,
  readSourceDepths,
  type SourceDepth,
  type SourceDepthsAnswer,
} from "./coloursApi";

/**
 * WP-0363 subject page parts (VV-0363-POLICY-012, 013; TD-030; decisions subject-page, out-of-reach; mock-up states subject,
 * subject-linked, subject-undo-busy): the read of sourcebook.depth.sources behind the read lines (again whenever the page reads
 * the subject again: after a link and at the end of its book update; a non-null run_id is followed with the existing run polling
 * and read once more when it ends), the read line under "Linked", the group line of a person and the out-of-reach block. A
 * failed read draws no read line and no group line; the block still lists the linked out-of-reach accounts from subject.get.
 */
export function useSourceDepths(subjectId: string, readKey: unknown, pollMs = RUN_POLL_MS): SourceDepthsAnswer | null {
  const [answer, setAnswer] = useState<SourceDepthsAnswer | null>(null);
  const [again, setAgain] = useState(0);
  const [runId, setRunId] = useState<string | null>(null);
  const ended = useRef(new Set<string>());

  useEffect(() => { setAnswer(null); }, [subjectId]);
  useEffect(() => {
    if (readKey === null) return;
    let live = true;
    readSourceDepths(subjectId)
      .then((next) => {
        if (!live) return;
        setAnswer(next);
        if (next.run_id && !ended.current.has(next.run_id)) setRunId(next.run_id);
      })
      .catch(() => { if (live) setAnswer(null); });
    return () => { live = false; };
  }, [subjectId, readKey, again]);

  useEffect(() => {
    if (!runId) return;
    let live = true;
    const poll = followColourRun(runId, pollMs, "subjects");
    void poll.finished.then((status) => {
      if (!live || !status) return;
      ended.current.add(runId);
      setRunId(null);
      setAgain((value) => value + 1);
    });
    return () => { live = false; poll.stop(); };
  }, [runId]);

  return answer && answer.subject_id === subjectId ? answer : null;
}

/** The depth read's own entry for a linked source of this subject (via own), if the read answered. */
export const ownDepth = (answer: SourceDepthsAnswer | null, sourceKey: string): SourceDepth | undefined =>
  answer?.sources.find((source) => source.source_key === sourceKey && source.via === "own");

/** "Read to its end · last full read 30 Nov 2026 …", "Not read to its end. …" or "Not measured yet." under "Linked". */
export function ReadLine({ depth }: { depth: SourceDepth | undefined }) {
  if (!depth || depth.group !== "reachable") return null;
  const tone = !depth.walk ? " sb-srcread-none" : depth.walk.qualifies ? "" : " sb-srcread-open";
  return <span className={`sb-srcread${tone}`} data-testid="sb-source-read">{readLineText(depth.walk)}</span>;
}

/** "Linked through the group: N sources of ODD YOUTH." (a person; the sources her groups bring). */
export function GroupLine({ answer, groupName }: { answer: SourceDepthsAnswer | null; groupName: (subjectId: string) => string }) {
  const viaGroup = (answer?.sources ?? []).filter((source) => source.via === "group");
  const keys = new Set(viaGroup.map((source) => source.source_key));
  if (!keys.size) return null;
  const groups = [...new Set(viaGroup.map((source) => source.group_subject_id).filter((id): id is string => Boolean(id)))].map(groupName).filter(Boolean);
  return <div className="sb-groupline" data-testid="sb-group-line">{groupLineText(keys.size, groups.join(", "))}</div>;
}

/** The out-of-reach block under the Sources table: plain lines, nothing scrolls. WP-0373: `addedBy` says who added an account, by source key. */
export function SubjectReach({ accounts, disabled, addedBy, onUnlink, onOpen }: {
  accounts: readonly SubjectSource[];
  disabled: boolean;
  addedBy?: ReadonlyMap<string, string>;
  onUnlink: (source: SubjectSource) => void;
  onOpen: () => void;
}) {
  return <div className="sb-oor-block" data-testid="sb-oor-block">
    {accounts.length ? <>
      <p className="sb-oor-line">{outOfReachLine(accounts.length)}</p>
      <p className="sb-oor-hint">{SOURCE_WORDS.oor_hint}</p>
      <ul className="sb-oor-accs" aria-label="Out-of-reach accounts">
        {accounts.map((source) => <li key={source.source_key} data-source-key={source.source_key}>
          <span>{handleOf(source)}</span><span className="sb-muted">{depthServiceWord(source.service)}</span>
          {addedBy?.has(source.source_key) ? <span className="sb-srcby" data-testid="sb-source-by">{addedBy.get(source.source_key)}</span> : null}
          <button type="button" disabled={disabled} data-agent-action-id={idFor(SB_IDS.oorUnlink, source.source_key)} data-agent-effect-class="reversible_state_change"
            onClick={() => onUnlink(source)}>{SOURCE_WORDS.oor_unlink}</button>
        </li>)}
      </ul>
    </> : null}
    <button type="button" disabled={disabled} data-agent-action-id={SB_IDS.oorOpen} data-agent-effect-class="read_only" onClick={onOpen}>{SOURCE_WORDS.oor_open}</button>
  </div>;
}
