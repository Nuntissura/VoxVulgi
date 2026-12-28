import { useEffect, useRef, useState } from "react";
import { FaceRegions, readRegionPercent, regionPercent, type RegionPercent } from "./FaceRegions";
import {
  analyzeFaces, applyFaceAction, previewFaceAction, readFacePeople, readFaces, type FaceAction, type FaceItem,
  type FaceObservation, type FaceOperation, type FacePerson, type FacePreview, type FaceReference,
} from "./faceReviewApi";
import { newOperationId, listSubjects, toSourcebookError, type SubjectEntry } from "./sourcebookApi";

type Editor = "manual" | "person" | "look" | "map" | "place" | "merge" | "split";
type Pending = { preview: FacePreview; title: string; operationId: string };
type Work = "analyze" | "preview" | "apply";
const blankRegion: RegionPercent = ["", "", "", ""];

export const faceReadAction = (name: string) => ({
  "data-agent-action-id": `sb-face-${name}`,
  "data-agent-effect-class": "read_only",
} as const);

const actionNames: Record<FaceAction["kind"], string> = {
  manual_face: "Add manual face", create_person: "Create Person", map_subject: "Change job mapping",
  create_look: "Create Look", place: "Assign face", same: "Confirm person", different: "Reject this match",
  not_sure: "Leave for review", this_is_not: "Reject confirmed person", remove_assignment: "Remove face assignment",
  merge_people: "Merge People", split_faces: "Move selected faces",
  authorize_exemplar: "Authorize as exemplar", remove_exemplar: "Remove exemplar authorization", undo: "Undo operation",
};

export function faceStateLabel(state: string): string {
  switch (state) {
    case "ready": case "complete": case "analyzed": return "Analysis ready";
    case "running": case "queued": case "analyzing": return "Analyzing…";
    case "no_faces": case "no_face": return "No faces detected";
    case "missing_model": case "model_missing": return "Face model unavailable";
    case "wrong_model": case "invalid_model": case "model_invalid": return "Face model could not be verified";
    case "not_analyzed": case "unanalysed": return "Analysis pending";
    case "unavailable": case "not_ready": return "Analysis unavailable";
    case "stale": return "Analysis needs refresh";
    case "target_only": case "target_only_candidate": return "Possible match: expected person only";
    case "target_with_others": return "Possible match: expected person with others";
    case "rival": case "rival_candidate": return "Possible wrong person";
    case "ambiguous": return "Ambiguous match";
    case "needs_review": return "Needs review";
    case "quality_blocked": return "Quality too low";
    case "no_usable_evidence": case "insufficient_evidence": case "competition_insufficient": return "Insufficient evidence";
    case "suggested": case "candidate": return "Suggestion";
    case "unknown": return "Unnamed";
    case "not_sure": return "Not sure";
    case "no_model": return "Face model unavailable";
    default: return state.replace(/_/g, " ");
  }
}

function nameFor(people: readonly FacePerson[], personId: string | null | undefined): string {
  return people.find(person => person.person_id === personId)?.label ?? "Person unavailable";
}

function faceSummary(face: FaceObservation, people: readonly FacePerson[]): string {
  if (face.assignment) return `Confirmed: ${nameFor(people, face.assignment.person_id)}`;
  if (face.proposal?.person_id) return `${faceStateLabel(face.proposal.state)}: ${face.proposal.label ?? nameFor(people, face.proposal.person_id)}`;
  return face.disposition ? faceStateLabel(face.disposition) : face.proposal ? faceStateLabel(face.proposal.state) : "Unnamed";
}

function faceRef(face: FaceObservation): FaceReference {
  return { face_id: face.face_id, face_revision: face.face_revision };
}

export function FaceReview({ itemId, stage, className = "" }: {
  itemId: string;
  stage: HTMLElement | null;
  className?: string;
}) {
  const [item, setItem] = useState<FaceItem>();
  const [refresh, setRefresh] = useState(0);
  const [selectedId, setSelectedId] = useState("");
  const [work, setWork] = useState<Work>();
  const [pending, setPending] = useState<Pending>();
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const [editor, setEditor] = useState<Editor>();
  const [region, setRegion] = useState<RegionPercent>(blankRegion);
  const previewRef = useRef<HTMLElement>(null);
  const mounted = useRef(false);
  const busy = useRef(false);
  const analyzeRetry = useRef<{ itemRevision: number; operationId: string } | null>(null);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useEffect(() => {
    let active = true;
    readFaces(itemId).then(reply => {
      if (!active) return;
      if (reply.item_id !== itemId) { setError("The reply did not match this picture."); return; }
      setItem(reply);
    }).catch(reason => {
      if (active) setError(toSourcebookError(reason).message);
    });
    return () => { active = false; };
  }, [itemId, refresh]);

  useEffect(() => {
    if (pending) previewRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [pending]);

  const selected = item?.faces.find(face => face.face_id === selectedId) ?? item?.faces[0];
  const marks = item?.faces.map((face, index) => ({
    id: face.face_id, label: String(index + 1), region: face.region, selected: face.face_id === selected?.face_id,
  })) ?? [];

  async function act(kind: Work, run: () => Promise<void>) {
    if (busy.current) return;
    busy.current = true;
    setWork(kind);
    setError("");
    try {
      await run();
    } catch (reason) {
      if (!mounted.current) return;
      const failure = toSourcebookError(reason);
      setError(failure.message);
      if (kind === "apply" && failure.code === "INVALID_INPUT") setPending(undefined);
      if (["REV_CONFLICT", "STORE_CONFLICT", "OPERATION_REUSED"].includes(failure.code)) {
        setPending(undefined);
        reload();
      }
    } finally {
      busy.current = false;
      if (mounted.current) setWork(undefined);
    }
  }

  function reload() {
    setRefresh(current => current + 1);
    setItem(undefined);
  }

  function analyze(current: FaceItem) {
    void act("analyze", async () => {
      const previous = analyzeRetry.current;
      const operationId = previous?.itemRevision === current.item_revision ? previous.operationId : newOperationId();
      analyzeRetry.current = { operationId, itemRevision: current.item_revision };
      const reply = await analyzeFaces(current, operationId);
      if (!mounted.current) return;
      if (reply.item_id !== itemId) throw new Error("The analysis did not match this picture.");
      analyzeRetry.current = null;
      setItem(reply);
    });
  }

  function preview(action: FaceAction) {
    if (!item || pending) return;
    void act("preview", async () => {
      const result = await previewFaceAction(item, action);
      if (mounted.current) setPending({ preview: result, title: actionNames[action.kind], operationId: newOperationId() });
    });
  }

  function apply(current: Pending) {
    void act("apply", async () => {
      const result = await applyFaceAction(current.preview.preview_id, current.operationId);
      if (!mounted.current) return;
      setStatus(`Saved. Operation ${result.operation_id}.`);
      setPending(undefined);
      setEditor(undefined);
      reload();
    });
  }

  const changeEditor = (next: Editor | undefined) => {
    setEditor(next);
    setPending(undefined);
    setError("");
    if (next === "manual") setRegion(blankRegion);
  };
  const draftRegion = editor === "manual" ? readRegionPercent(region) : null;
  const disabled = !!work || !!pending;
  const analysisPending = ["running", "queued", "analyzing"].includes(item?.analysis.state ?? "");

  return <section className={`sb-face-review ${className}`} aria-label="Face review" data-testid="sb-face-review" data-agent-scroll-region="true">
    <FaceRegions stage={stage} marks={marks} draft={draftRegion}
      onDraw={editor === "manual" && !disabled ? next => setRegion(regionPercent(next)) : undefined} />
    <div className="sb-face-toolbar">
      <strong>Face review</strong>
      {item && <span role="status">{faceStateLabel(item.analysis.state)}{item.analysis.reason && ` · ${item.analysis.reason}`}</span>}
      {!work && <button type="button" disabled={!!pending} {...faceReadAction("refresh")}
        onClick={() => { setError(""); reload(); }}>Refresh faces</button>}
      {item && <button type="button" disabled={disabled || analysisPending} onClick={() => analyze(item)}>Analyze picture</button>}
      {item && <button type="button" disabled={disabled} aria-pressed={editor === "manual"} {...faceReadAction("manual")}
        onClick={() => changeEditor(editor === "manual" ? undefined : "manual")}>Add manual face</button>}
    </div>
    {error && <p className="sb-face-error" role="alert">{error}</p>}
    {status && <p role="status" data-testid="sb-face-receipt">{status}</p>}
    {work && <p role="status">{work === "analyze" ? "Analyzing picture…" : work === "preview" ? "Preparing preview…" : "Saving face review…"}</p>}
    {!item && !error && <p role="status">Reading faces…</p>}
    {item && <>
      <div className="sb-face-work">
        <div>
          {item.faces.length
            ? <ol className="sb-face-list" aria-label="Faces in this picture">
              {item.faces.map((face, index) => <li key={face.face_id}><button type="button" disabled={disabled}
                aria-pressed={face.face_id === selected?.face_id} {...faceReadAction(`pick.${face.face_id}`)}
                onClick={() => { setSelectedId(face.face_id); changeEditor(undefined); }}>
                <span>Face {index + 1}{face.manual && " · Manual"}</span><span>{faceSummary(face, item.people)}</span>
              </button></li>)}
            </ol>
            : <p>No face regions to review. Add a manual face if you see one.</p>}
          {!!item.held_faces?.length && <details>
            <summary>Prior face decisions held for review ({item.held_faces.length})</summary>
            <ul className="sb-face-list">{item.held_faces.map(face => <li key={face.face_id}>
              {face.assignment ? `Previously confirmed: ${nameFor(item.people, face.assignment.person_id)}. ` : ""}
              {face.reason === "source_changed" ? "The source changed." : face.reason === "region_unresolved"
                ? "The new analysis could not match the previous region." : face.reason}
            </li>)}</ul>
          </details>}
          {item.groups.length > 0 && <ul aria-label="Unnamed groups" className="sb-face-list">
            {item.groups.map((group, index) => <li key={group.group_id}><span>
              {group.label ?? `Unnamed group ${index + 1}`} · {group.face_ids.length} faces
            </span></li>)}
          </ul>}
        </div>
        <div className="sb-face-detail">
          {selected && <FaceDetail face={selected} people={item.people} disabled={disabled} preview={preview}
            onPlace={() => changeEditor("place")} />}
          <div className="sb-face-toolbar">
            <EditorButton mode="person" current={editor} disabled={disabled} onPick={changeEditor}>New Person</EditorButton>
            <EditorButton mode="look" current={editor} disabled={disabled || !item.people.length} onPick={changeEditor}>New Look</EditorButton>
            <EditorButton mode="map" current={editor} disabled={disabled || !item.people.length} onPick={changeEditor}>Map to subject</EditorButton>
            <EditorButton mode="merge" current={editor} disabled={disabled || item.people.length < 2} onPick={changeEditor}>Merge People</EditorButton>
            <EditorButton mode="split" current={editor} disabled={disabled || !selected?.assignment || item.people.length < 2} onPick={changeEditor}>Split faces</EditorButton>
          </div>
          {item.operations.some(operation => !operation.undone) && <details>
            <summary>Face review history</summary>
            <ul className="sb-face-list">{item.operations.filter(operation => !operation.undone).map(operation =>
              <FaceUndo key={operation.operation_id} operation={operation} disabled={disabled} preview={preview} />)}
            </ul>
          </details>}
        </div>
      </div>
      {editor === "manual" && <div className="sb-face-editor">
        <p>Drag on the picture or enter percentages measured from the top left.</p>
        <div className="sb-face-toolbar">
          {["Left", "Top", "Width", "Height"].map((label, index) => <label key={label} className="sb-inline">{label} (%)
            <input type="text" inputMode="decimal" maxLength={8} value={region[index]} disabled={disabled}
              {...faceReadAction(`region-${label.toLowerCase()}`)} data-agent-input-kind="text" onChange={event => {
                const next = [...region] as RegionPercent;
                next[index] = event.currentTarget.value;
                setRegion(next);
              }} />
          </label>)}
          <button type="button" disabled={!draftRegion || disabled} {...faceReadAction("preview-manual")}
            onClick={() => draftRegion && preview({ kind: "manual_face", region: draftRegion })}>Preview region</button>
          <button type="button" disabled={disabled} {...faceReadAction("cancel-editor")} onClick={() => changeEditor(undefined)}>Cancel</button>
        </div>
      </div>}
      {editor && editor !== "manual" && <FaceEditor key={`${editor}.${selected?.face_id}`} mode={editor} item={item}
        face={selected} disabled={disabled} preview={preview} close={() => changeEditor(undefined)} />}
      {pending && <section ref={previewRef} className="sb-face-preview" aria-label="Preview face review" data-testid="sb-face-preview">
        <strong>{pending.title}</strong>
        <ul>{pending.preview.affected.map(({ kind, id, summary }) => <li key={`${kind}.${id}`}>{summary}</li>)}</ul>
        <div className="sb-face-toolbar">
          <button type="button" className="btn-primary" disabled={!!work} onClick={() => apply(pending)}>{error ? "Retry save" : "Apply face review"}</button>
          <button type="button" disabled={!!work} {...faceReadAction("cancel-preview")}
            onClick={() => { setError(""); setPending(undefined); }}>Cancel preview</button>
        </div>
      </section>}
    </>}
  </section>;
}

function FaceDetail({ face, people, disabled, preview, onPlace }: {
  face: FaceObservation;
  people: readonly FacePerson[];
  disabled: boolean;
  preview: (action: FaceAction) => void;
  onPlace: () => void;
}) {
  const proposal = face.proposal;
  const candidate = proposal?.person_id;
  const suggested = proposal?.state === "suggested";
  const confirmed = face.assignment?.person_id;
  const assigned = people.find(person => person.person_id === face.assignment?.person_id);
  const look = assigned?.looks?.find(option => option.look_id === face.assignment?.look_id);
  const proposedLook = people.find(person => person.person_id === candidate)?.looks?.find(option => option.look_id === proposal?.look_id);
  const competitor = proposal?.competitor_person_id && people.find(person => person.person_id === proposal.competitor_person_id);
  const support = proposal?.exemplar_ids?.length ?? 0;
  const evidence = [...new Set([
    face.quality, proposal?.reason, ...(face.reasons ?? []),
    competitor && `Compared with ${competitor.label}`,
    support > 0 ? `${support} reviewed exemplar${support === 1 ? "" : "s"}` : undefined,
  ].filter(Boolean))];
  return <div data-testid="sb-face-detail">
    <strong>{faceSummary(face, people)}</strong>
    {face.assignment && <p>Look: {look?.label ?? "Unsorted"}{face.trusted && " · Authorized exemplar"}</p>}
    {face.assignment && proposal && <p>{faceStateLabel(proposal.state)}
      {candidate ? `: ${proposal.label ?? nameFor(people, candidate)}` : ""}</p>}
    {proposedLook && <p>Suggested Look: {proposedLook.label}</p>}
    {evidence.length > 0 && <ul className="sb-face-reasons" aria-label="Quality and evidence">
      {evidence.map(reason => <li key={reason}>{reason}</li>)}
    </ul>}
    <div className="sb-face-toolbar">
      {candidate && suggested && (["same", "different", "not_sure"] as const).map((kind, index) =>
        <button key={kind} type="button" disabled={disabled} {...faceReadAction(kind)}
          onClick={() => preview({ kind, ...faceRef(face), person_id: candidate })}>
          {["Same", "Different", "Not sure"][index]}
        </button>)}
      {confirmed && <>
        <button type="button" disabled={disabled} {...faceReadAction("wrong-confirmed")}
          onClick={() => preview({ kind: "this_is_not", ...faceRef(face), person_id: confirmed })}>This is someone else</button>
        <button type="button" disabled={disabled} {...faceReadAction("remove-assignment")}
          onClick={() => preview({ kind: "remove_assignment", ...faceRef(face), person_id: confirmed })}>Remove assignment</button>
      </>}
      <button type="button" disabled={disabled || !people.length} {...faceReadAction("place")} onClick={onPlace}>
        {face.assignment ? "Change person or Look" : "Assign person"}
      </button>
      {face.trusted || face.exemplar_eligible ? <button type="button" disabled={disabled}
        {...faceReadAction(face.trusted ? "untrust" : "trust")}
        onClick={() => preview({ kind: face.trusted ? "remove_exemplar" : "authorize_exemplar", ...faceRef(face) })}>
        {face.trusted ? "Remove exemplar authorization" : "Authorize exemplar"}
      </button> : null}
    </div>
  </div>;
}

function FaceUndo({ operation, disabled, preview }: {
  operation: FaceOperation; disabled: boolean; preview: (action: FaceAction) => void;
}) {
  const [picked, setPicked] = useState<Set<string>>();
  const allFacts = operation.facts ?? [];
  const eligible = allFacts.filter(fact => fact.current !== false);
  const partial = picked || eligible.length !== allFacts.length;
  const facts = partial ? eligible.filter(fact => !picked || picked.has(fact.key)).map(fact => fact.key) : undefined;
  return <li>
    <div className="sb-face-toolbar">
      <span>{operation.summary ?? operation.operation_id}</span>
      <button type="button" disabled={disabled || facts?.length === 0} {...faceReadAction(`undo.${operation.operation_id}`)}
        onClick={() => preview({ kind: "undo", operation_id: operation.operation_id, ...(facts && { facts }) })}>Preview undo</button>
    </div>
    {(allFacts.length > 1 || (allFacts.length > 0 && !eligible.length)) && <details>
      <summary>Choose facts to undo</summary>
      <div className="sb-face-toolbar">
        {allFacts.map((fact, index) => <button key={fact.key} type="button" disabled={disabled || fact.current === false}
          aria-pressed={fact.current !== false && (picked?.has(fact.key) ?? true)} {...faceReadAction(`undo-pick.${operation.operation_id}.${index + 1}`)}
          onClick={() => setPicked(current => {
            const next = new Set(current ?? eligible.map(row => row.key));
            if (!next.delete(fact.key)) next.add(fact.key);
            return next;
          })}>{fact.summary ?? fact.key}{fact.current === false && " · Changed since"}</button>)}
      </div>
    </details>}
  </li>;
}

function EditorButton({ mode, current, onPick, children, disabled }: {
  mode: Editor; current?: Editor; onPick: (mode?: Editor) => void; children: string; disabled: boolean;
}) {
  return <button type="button" aria-pressed={mode === current} disabled={disabled} {...faceReadAction(`edit-${mode}`)}
    onClick={() => onPick(mode === current ? undefined : mode)}>{children}</button>;
}

const editorTitle = {
  person: "New Person", look: "New Look", map: "Map Person to a subject", place: "Assign face",
  merge: "Merge People", split: "Move faces to another Person",
};

function FaceEditor({ mode, item, face, disabled, preview, close }: {
  mode: Exclude<Editor, "manual">;
  item: FaceItem;
  face?: FaceObservation;
  disabled: boolean;
  preview: (action: FaceAction) => void;
  close: () => void;
}) {
  const from = face?.assignment?.person_id;
  const [person, setPerson] = useState(mode === "place" ? from ?? "" : "");
  const [target, setTarget] = useState("");
  const [look, setLook] = useState(mode === "place" ? face?.assignment?.look_id ?? "" : "");
  const [name, setName] = useState("");
  const [subject, setSubject] = useState("");
  const [subjects, setSubjects] = useState<readonly SubjectEntry[]>();
  const [subjectError, setSubjectError] = useState("");
  const [selected, setSelected] = useState<Set<string>>(() => new Set(face && mode === "split" ? [face.face_id] : []));
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState<{ query: string; cursor?: string }>();
  const [matches, setMatches] = useState<{ people: FacePerson[]; next_cursor?: string | null }>();
  const [searchError, setSearchError] = useState("");
  const [retained, setRetained] = useState<FacePerson[]>([]);
  const people = [...new Map([...(matches?.people ?? []), ...retained, ...item.people].map(row => [row.person_id, row])).values()];
  const personInfo = people.find(row => row.person_id === person);

  useEffect(() => {
    if (!search) return;
    let active = true;
    setMatches(undefined);
    setSearchError("");
    readFacePeople(search.query, search.cursor).then(result => { if (active) setMatches(result); })
      .catch(reason => { if (active) setSearchError(toSourcebookError(reason).message); });
    return () => { active = false; };
  }, [search]);

  useEffect(() => {
    if (mode !== "map" && mode !== "person") return;
    let active = true;
    listSubjects(false, true, null).then(result => {
      if (active) setSubjects(result.subjects.filter(row => row.kind === "person" && row.state === "active"));
    }).catch(reason => {
      if (active) setSubjectError(toSourcebookError(reason).message);
    });
    return () => { active = false; };
  }, [mode]);

  const selectedLabel = name.trim();
  const splitFaces = item.faces.filter(row => row.assignment?.person_id === from);
  function draftAction(): FaceAction | null {
    switch (mode) {
      case "person": return selectedLabel.length ? { kind: "create_person", label: selectedLabel, ...(subject && { subject_id: subject }) } : null;
      case "look": return selectedLabel.length && person ? { kind: "create_look", label: selectedLabel, person_id: person } : null;
      case "map": return subjects && person && (personInfo?.subject_id ?? "") !== subject
        ? { kind: "map_subject", person_id: person, subject_id: subject || null } : null;
      case "place": return person && face ? { kind: "place", ...faceRef(face), person_id: person, ...(look && { look_id: look }) } : null;
      case "merge": return person && target && person !== target ? { kind: "merge_people", from_person_id: person, into_person_id: target } : null;
      case "split": {
        const faces = splitFaces.filter(row => selected.has(row.face_id)).map(faceRef);
        return from && target && from !== target && faces.length ? { kind: "split_faces", from_person_id: from, into_person_id: target, faces } : null;
      }
    }
  }

  function changePerson(value: string) {
    setPerson(value);
    setLook("");
    setSubject(people.find(row => row.person_id === value)?.subject_id ?? "");
  }

  const peopleSelect = (title: string, id: string, value: string, omit: string | undefined, change: (value: string) => void) =>
    <label className="sb-inline">{title}
      <select value={value} disabled={disabled} {...faceReadAction(id)} data-agent-input-kind="select" onChange={event => change(event.currentTarget.value)}>
        <option value="">Choose Person</option>
        {people.filter(row => row.person_id !== omit).map(row => <option key={row.person_id} value={row.person_id}>{row.label}</option>)}
      </select>
    </label>;

  const action = draftAction();
  return <form className="sb-face-editor" aria-label={editorTitle[mode]} onSubmit={event => {
    event.preventDefault();
    if (action && !disabled) preview(action);
  }}>
    <strong>{editorTitle[mode]}</strong>
    {item.more_people_or_looks && mode !== "person" && <div className="sb-face-toolbar">
      <label className="sb-inline">Find another Person
        <input type="search" dir="auto" maxLength={160} value={query} disabled={disabled}
          {...faceReadAction("editor-query")} data-agent-input-kind="text" onChange={event => setQuery(event.currentTarget.value)} />
      </label>
      <button type="button" disabled={disabled} {...faceReadAction("editor-search")} onClick={() => {
        setRetained(people.filter(row => row.person_id === person || row.person_id === target));
        setSearch({ query: query.trim() });
      }}>Find</button>
      {matches?.next_cursor && <button type="button" disabled={disabled} {...faceReadAction("editor-more-people")} onClick={() => {
        setRetained(people.filter(row => row.person_id === person || row.person_id === target));
        if (search && matches.next_cursor) setSearch({ ...search, cursor: matches.next_cursor });
      }}>More People</button>}
      {search && !matches && !searchError && <span role="status">Reading People…</span>}
      {matches?.people.length === 0 && <span>No matching People.</span>}
      {searchError && <span role="alert">{searchError}</span>}
    </div>}
    <div className="sb-face-toolbar">
      {mode !== "person" && mode !== "split" && peopleSelect(mode === "merge" ? "From Person" : "Person", "editor-person", person, target || undefined, changePerson)}
      {(mode === "person" || mode === "look") && <label className="sb-inline">Name
        <input type="text" dir="auto" maxLength={160} value={name} disabled={disabled}
          {...faceReadAction("editor-name")} data-agent-input-kind="text" onChange={event => setName(event.currentTarget.value)} />
      </label>}
      {(mode === "person" || mode === "map") && <label className="sb-inline">Sourcebook subject
        <select value={subject} disabled={disabled || !subjects} {...faceReadAction("editor-subject")} data-agent-input-kind="select"
          onChange={event => setSubject(event.currentTarget.value)}>
          <option value="">No mapping</option>
          {subjects?.map(row => <option key={row.subject_id} value={row.subject_id}>{row.name}</option>)}
        </select>
      </label>}
      {mode === "place" && <label className="sb-inline">Look
        <select value={look} disabled={disabled || !person} {...faceReadAction("editor-look")} data-agent-input-kind="select"
          onChange={event => setLook(event.currentTarget.value)}>
          <option value="">Unsorted</option>
          {personInfo?.looks?.map(row => <option key={row.look_id} value={row.look_id}>{row.label}</option>)}
        </select>
      </label>}
      {mode === "merge" && peopleSelect("Into Person", "editor-target", target, person, setTarget)}
      {mode === "split" && <>
        <span>From {nameFor(item.people, from)}</span>
        {peopleSelect("Into Person", "editor-target", target, from, setTarget)}
      </>}
    </div>
    {subjectError && <p role="alert">Could not list Sourcebook subjects. {subjectError}</p>}
    {mode === "split" && <div className="sb-face-toolbar" aria-label="Faces to move">
      {splitFaces.map(row => <button key={row.face_id} type="button" disabled={disabled} aria-pressed={selected.has(row.face_id)}
        {...faceReadAction(`split-pick.${row.face_id}`)} onClick={() => setSelected(current => {
          const next = new Set(current);
          if (!next.delete(row.face_id)) next.add(row.face_id);
          return next;
        })}>Face {item.faces.indexOf(row) + 1}</button>)}
    </div>}
    <div className="sb-face-toolbar">
      <button type="submit" disabled={disabled || !action} {...faceReadAction(`preview-${mode}`)}>Preview change</button>
      <button type="button" disabled={disabled} {...faceReadAction("cancel-editor")} onClick={close}>Cancel</button>
    </div>
  </form>;
}
