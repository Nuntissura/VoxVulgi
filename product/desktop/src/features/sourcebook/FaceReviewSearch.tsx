import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { MediaLibraryPlayback } from "../../components/archiver/MediaLibraryPlayback";
import { FaceReview, faceReadAction, faceStateLabel } from "./FaceReview";
import { FaceRegions, type FaceRegionMark } from "./FaceRegions";
import type { GalleryRowsAnswer } from "./galleryCollection";
import { mediaKind } from "./galleryModel";
import { readFacePeople, readJobFaces, readPersonFaces, type FacePerson, type FaceSearchItem } from "./faceReviewApi";
import { sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";

export function useFacePage<T extends { next_cursor?: string | null }>(read: (cursor?: string) => Promise<T>) {
  const [cursors, setCursors] = useState<string[]>([]);
  const [result, setResult] = useState<T>();
  const [refresh, setRefresh] = useState(0);
  const [error, setError] = useState("");
  const cursor = cursors[cursors.length - 1];
  useEffect(() => {
    let active = true;
    setError("");
    setResult(undefined);
    read(cursor).then(reply => { if (active) setResult(reply); })
      .catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; };
  }, [cursor, read, refresh]);
  const next = result?.next_cursor;
  return { result, error, index: cursors.length, next: next ? () => setCursors([...cursors, next]) : undefined,
    previous: cursors.length ? () => setCursors(cursors.slice(0, -1)) : undefined,
    refresh: () => setRefresh(current => current + 1) };
}

export function FacePages({ scope, index, next, previous, refresh }: {
  scope: string; index: number; next?: () => void; previous?: () => void; refresh: () => void;
}) {
  return <div className="sb-face-toolbar">
    {(index > 0 || next) && <>
      <button type="button" disabled={!previous} {...faceReadAction(`${scope}-previous`)} onClick={previous}>Previous</button>
      <span>Page {index + 1}</span>
      <button type="button" disabled={!next} {...faceReadAction(`${scope}-next`)} onClick={next}>Next</button>
    </>}
    <button type="button" {...faceReadAction(`${scope}-refresh`)} onClick={refresh}>Refresh</button>
  </div>;
}

export function FaceReviewPicture({ item, groupMark, reviewOnly = false }: {
  item: FaceSearchItem; groupMark?: FaceRegionMark & { sourceRevision: string }; reviewOnly?: boolean;
}) {
  const [path, setPath] = useState("");
  const [error, setError] = useState("");
  const [stage, setStage] = useState<HTMLDivElement | null>(null);
  useEffect(() => {
    let active = true;
    const route = "sourcebook.gallery.rows";
    sourcebookInvoke<GalleryRowsAnswer>(route, { item_ids: [item.item_id], query: null, subject_id: null, source_key: null },
      { requestId: sourcebookRequestId(route, "faces") }).then(reply => {
      if (!active) return;
      const row = reply.rows.find(entry => entry.id === item.item_id);
      if (!row?.media_path || mediaKind(row) !== "image") {
        setError("The original is unavailable.");
        return;
      }
      if (groupMark && row.scrape_id !== groupMark.sourceRevision) {
        setError("The original changed. Refresh the group results.");
        return;
      }
      setPath(row.media_path);
    }).catch(() => { if (active) setError("Could not read the original picture."); });
    return () => { active = false; };
  }, [item.item_id, groupMark?.sourceRevision]);

  return <>
    <div className="sb-face-picture" ref={setStage}>
      {path ? <MediaLibraryPlayback itemId={item.item_id} path={path} mediaKind="image" />
        : error ? <p role="alert">{error}</p> : <p role="status">Opening picture…</p>}
    </div>
    {groupMark && path && <FaceRegions stage={stage} marks={[groupMark]} />}
    {!groupMark && !reviewOnly && <FaceReview itemId={item.item_id} stage={stage} />}
  </>;
}

export function JobFaceReview({ subjectId, jobId }: { subjectId: string; jobId: string }) {
  const [open, setOpen] = useState(false);
  return <section className="sb-face-section" aria-label="Job face review">
    <div className="sb-face-toolbar">
      <button type="button" aria-expanded={open} {...faceReadAction("job")} onClick={() => setOpen(current => !current)}>
        {open ? "Hide identity review" : "Review identity in this job"}
      </button>
    </div>
    {open && <JobFaceRows key={`${subjectId}.${jobId}`} subjectId={subjectId} jobId={jobId} />}
  </section>;
}

function JobFaceRows({ subjectId, jobId }: { subjectId: string; jobId: string }) {
  const read = useCallback((cursor?: string) => readJobFaces(subjectId, jobId, cursor), [subjectId, jobId]);
  const page = useFacePage(read);
  const [picked, setPicked] = useState<FaceSearchItem>();
  const move = (step?: () => void) => step ? () => { setPicked(undefined); step(); } : undefined;
  const result = page.result?.job_id === jobId ? page.result : undefined;
  return <>
    {page.error ? <p role="alert">{page.error}</p> : !page.result ? <p role="status">Reading job identity review…</p>
      : !result ? <p role="alert">The results did not match this job.</p>
      : <>
        <p>{result.expected_person ? `Expected person: ${result.expected_person.label}` : "Map a Person to this job’s subject to compare identities."}</p>
        <FacePages scope="job" {...page} next={move(page.next)} previous={move(page.previous)}
          refresh={() => { setPicked(undefined); page.refresh(); }} />
        {result.items.length ? <ul className="sb-face-list" aria-label="Job pictures">
          {result.items.map(row => <li key={row.item_id} className="sb-face-toolbar">
            <span>{row.title || row.item_id}</span>
            <strong>{faceStateLabel(row.state)}</strong>
            {row.reason && <span>{row.reason}</span>}
            <button type="button" aria-pressed={picked?.item_id === row.item_id} {...faceReadAction(`job-pick.${row.item_id}`)}
              onClick={() => setPicked(picked?.item_id === row.item_id ? undefined : row)}>Inspect faces</button>
          </li>)}
        </ul> : <p>No pictures in this job’s identity review.</p>}
        {picked && <FaceReviewPicture key={picked.item_id} item={picked} />}
      </>}
    {!result && page.error && <FacePages scope="job" {...page} />}
  </>;
}

export function GalleryPeopleSearch() {
  const [query, setQuery] = useState("");
  const [draft, setDraft] = useState("");
  const [search, setSearch] = useState(0);
  const panelRef = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (!panel) return;
    panel.scrollTop = 0;
    const gallery = panel.parentElement;
    if (!gallery?.classList.contains("sb-panel") || gallery.scrollHeight <= gallery.clientHeight) return;
    const bounds = panel.getBoundingClientRect();
    const viewport = gallery.getBoundingClientRect();
    const spaceAbove = bounds.top - viewport.top;
    const clippedBelow = bounds.bottom - viewport.bottom;
    if (spaceAbove < 0) gallery.scrollTop += spaceAbove;
    else if (clippedBelow > 0) gallery.scrollTop += Math.min(spaceAbove, clippedBelow);
  }, [search]);

  return <section ref={panelRef} className="sb-face-section sb-face-search sb-face-people"
    aria-label="Gallery People search" data-agent-scroll-region="true">
    <form className="sb-face-toolbar" onSubmit={event => {
      event.preventDefault();
      setQuery(draft.trim());
      setSearch(value => value + 1);
    }}>
      <label className="sb-inline">Person name
        <input type="search" dir="auto" maxLength={120} value={draft} {...faceReadAction("people-query")} data-agent-input-kind="text"
          onChange={event => setDraft(event.currentTarget.value)} />
      </label>
      <button type="submit" {...faceReadAction("people-search")}>Find People</button>
    </form>
    <PeopleMatches key={search} query={query} />
  </section>;
}

function PeopleMatches({ query }: { query: string }) {
  const read = useCallback((cursor?: string) => readFacePeople(query, cursor), [query]);
  const page = useFacePage(read);
  const [selected, setSelected] = useState<FacePerson>();
  const move = (step?: () => void) => step ? () => { setSelected(undefined); step(); } : undefined;
  return <>
    {page.error ? <p role="alert">{page.error}</p> : !page.result ? <p role="status">Reading People…</p> :
      page.result.people.length ? <div className="sb-face-toolbar" aria-label="Matching People">
        {page.result.people.map(person => <button key={person.person_id} type="button" aria-pressed={selected?.person_id === person.person_id}
          {...faceReadAction(`person.${person.person_id}`)} onClick={() => setSelected(person)}>{person.label}</button>)}
      </div> : <p>No matching People.</p>}
    <FacePages scope="people" {...page} next={move(page.next)} previous={move(page.previous)}
      refresh={() => { setSelected(undefined); page.refresh(); }} />
    {selected && <PersonPictures key={selected.person_id} person={selected} />}
  </>;
}

function PersonPictures({ person }: { person: FacePerson }) {
  const read = useCallback((cursor?: string) => readPersonFaces(person.person_id, cursor), [person.person_id]);
  const page = useFacePage(read);
  const [picked, setPicked] = useState<FaceSearchItem>();
  const move = (step?: () => void) => step ? () => { setPicked(undefined); step(); } : undefined;
  return <div aria-label={`Pictures confirmed for ${person.label}`}>
    <strong>Pictures confirmed for {person.label}</strong>
    {page.error ? <p role="alert">{page.error}</p> : !page.result ? <p role="status">Reading confirmed pictures…</p> :
      page.result.items.length ? <ul className="sb-face-list">
        {page.result.items.map(item => <li key={item.item_id} className="sb-face-toolbar">
          <span>{item.title || item.item_id}</span>
          <button type="button" aria-pressed={picked?.item_id === item.item_id} {...faceReadAction(`person-pick.${item.item_id}`)}
            onClick={() => setPicked(picked?.item_id === item.item_id ? undefined : item)}>Inspect faces</button>
        </li>)}
      </ul> : <p>No confirmed pictures for this Person.</p>}
    <FacePages scope="person-items" {...page} next={move(page.next)} previous={move(page.previous)}
      refresh={() => { setPicked(undefined); page.refresh(); }} />
    {picked && <FaceReviewPicture key={picked.item_id} item={picked} />}
  </div>;
}
