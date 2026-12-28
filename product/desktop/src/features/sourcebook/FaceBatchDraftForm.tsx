import { useCallback, useState } from "react";
import type { BucketChoice } from "./BucketBar";
import { faceReadAction } from "./FaceReview";
import { FacePages, useFacePage } from "./FaceReviewSearch";
import type { FaceBatchDraft } from "./faceBatchApi";
import { readFacePeople, type FacePerson } from "./faceReviewApi";
import { labelOf, type SubjectCatalogState } from "./subjectCatalog";
import { entriesOf, type TagCatalogState } from "./tagCatalog";

export function FaceBatchDraftForm({ catalog, buckets, subjects, disabled, onPreview }: {
  catalog: TagCatalogState;
  buckets: readonly BucketChoice[];
  subjects: SubjectCatalogState;
  disabled: boolean;
  onPreview: (draft: FaceBatchDraft, targetLabel: string) => void;
}) {
  const [person, setPerson] = useState<FacePerson>();
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [kind, setKind] = useState<"tag" | "filing">("tag");
  const [tag, setTag] = useState("");
  const [bucket, setBucket] = useState("");
  const tags = entriesOf(catalog, "tag");
  const selectedTag = tags.find(entry => entry.tag_id === tag);
  const selectedBucket = buckets.find(entry => entry.id === bucket);
  const effect = kind === "tag"
    ? selectedTag && { kind, tag_id: selectedTag.tag_id, linked: true }
    : selectedBucket && { kind, destination_bucket_id: selectedBucket.id };

  return <>
    <div className="sb-face-toolbar">
      <label className="sb-inline">Find target Person
        <input type="search" dir="auto" maxLength={160} value={query} disabled={disabled}
          {...faceReadAction("batch-person-query")} data-agent-input-kind="text" onChange={event => setQuery(event.currentTarget.value)} />
      </label>
      <button type="button" disabled={disabled} {...faceReadAction("batch-person-search")} onClick={() => setSearch(query.trim())}>Find</button>
    </div>
    <FaceBatchPersonPicker key={search} query={search} selected={person} disabled={disabled} onPick={setPerson} />
    <div className="sb-face-toolbar">
      <label className="sb-inline">Batch action
        <select value={kind} disabled={disabled} {...faceReadAction("batch-kind")} data-agent-input-kind="select"
          onChange={event => setKind(event.currentTarget.value === "filing" ? "filing" : "tag")}>
          <option value="tag">Add tag</option>
          <option value="filing">Move to bucket</option>
        </select>
      </label>
      {kind === "tag" ? <label className="sb-inline">Tag
        <select value={tag} disabled={disabled || !tags.length}
          {...faceReadAction("batch-tag")} data-agent-input-kind="select" onChange={event => setTag(event.currentTarget.value)}>
          <option value="">Choose tag</option>
          {tags.map(entry => <option key={entry.tag_id} value={entry.tag_id}>{entry.name}</option>)}
        </select>
      </label> : <>
        <label className="sb-inline">Destination bucket
          <select value={bucket} disabled={disabled || !buckets.length}
            {...faceReadAction("batch-bucket")} data-agent-input-kind="select" onChange={event => setBucket(event.currentTarget.value)}>
            <option value="">Choose bucket</option>
            {buckets.map(entry => <option key={entry.id} value={entry.id}>
              {entry.label}{entry.subject_id ? ` · ${labelOf(subjects, entry.subject_id)}` : ""} · {entry.id}
            </option>)}
          </select>
        </label>
        {!buckets.length && <span>Open Buckets in the Gallery toolbar to load destinations.</span>}
      </>}
      <button type="button" disabled={disabled || !person || !effect} {...faceReadAction("batch-preview")}
        onClick={() => { if (person && effect) onPreview({ target_person_id: person.person_id, action: effect }, person.label); }}>Preview batch</button>
    </div>
    {kind === "tag" && !tags.length && <p>{catalog.error || (catalog.loaded ? "Define an active tag in Gallery to use it here." : "Reading Gallery tags…")}</p>}
  </>;
}

function FaceBatchPersonPicker({ query, selected, disabled, onPick }: {
  query: string; selected?: FacePerson; disabled: boolean; onPick: (person?: FacePerson) => void;
}) {
  const read = useCallback((cursor?: string) => readFacePeople(query, cursor), [query]);
  const page = useFacePage(read);
  const people = page.result?.people ?? [];
  const options = selected && !people.some(person => person.person_id === selected.person_id) ? [selected, ...people] : people;

  return <>
    <div className="sb-face-toolbar">
      <label className="sb-inline">Target Person
        <select value={selected?.person_id ?? ""} disabled={disabled || !options.length}
          {...faceReadAction("batch-person")} data-agent-input-kind="select"
          onChange={event => onPick(options.find(person => person.person_id === event.currentTarget.value))}>
          <option value="">Choose Person</option>
          {options.map(person => <option key={person.person_id} value={person.person_id}>{person.label}</option>)}
        </select>
      </label>
      {page.error ? <span role="alert">{page.error}</span> : !page.result ? <span role="status">Reading People…</span>
        : !people.length && <span>No matching People.</span>}
    </div>
    {(page.next || page.previous || page.error) && !disabled && <FacePages scope="batch-people" {...page} />}
  </>;
}
