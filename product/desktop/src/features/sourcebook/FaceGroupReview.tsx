import { useEffect, useState } from "react";
import { faceReadAction } from "./FaceReview";
import { FaceReviewPicture } from "./FaceReviewSearch";
import { readFaceGroups, type GroupMember, type GroupReview } from "./faceReviewApi";
import { toSourcebookError } from "./sourcebookApi";

const excludedLabels: Record<string, string> = {
  analysis_required: "Analyze this picture first.",
  analysis_stale_or_incomplete: "Review or refresh this picture’s analysis.",
};

export function FaceGroupReview({ itemIds, selectionChanged, close }: {
  itemIds: readonly string[];
  selectionChanged: boolean;
  close: () => void;
}) {
  const [result, setResult] = useState<GroupReview>();
  const [error, setError] = useState("");
  const [refresh, setRefresh] = useState(0);
  const [picked, setPicked] = useState<GroupMember>();
  useEffect(() => {
    let active = true;
    setResult(undefined);
    setPicked(undefined);
    setError("");
    readFaceGroups(itemIds).then(answer => {
      if (!active) return;
      if (answer.item_count !== itemIds.length
        || answer.groups.some(group => group.members.some(member => !itemIds.includes(member.item_id)))
        || answer.excluded.some(row => !itemIds.includes(row.item_id))) {
        setError("The group results did not match these pictures.");
        return;
      }
      setResult(answer);
    }).catch(reason => {
      if (active) setError(toSourcebookError(reason).message);
    });
    return () => { active = false; };
  }, [itemIds, refresh]);

  const pictureLabel = (id: string) => `Picture ${itemIds.indexOf(id) + 1}`;
  return <section className="sb-face-section sb-face-search" aria-label="Unnamed face groups" data-testid="sb-face-groups-panel"
    data-agent-scroll-region="true">
    <div className="sb-face-toolbar">
      <strong>Unnamed face groups</strong>
      <span>{itemIds.length} pictures in this review</span>
      <button type="button" {...faceReadAction("groups-refresh")} onClick={() => setRefresh(count => count + 1)}>Refresh results</button>
      <button type="button" {...faceReadAction("groups-close")} onClick={close}>Close groups</button>
    </div>
    {selectionChanged && <p role="status">Gallery selection changed. These results still use the original selection.</p>}
    {error ? <p role="alert">{error}</p> : !result ? <p role="status">Comparing existing face evidence…</p> : <>
      <p role="status">{result.evaluated_items} of {result.item_count} pictures evaluated.
        {result.status === "incomplete" && " Some pictures have incomplete or unavailable evidence."}</p>
      {result.groups.length > 0 ? <ol className="sb-face-list" aria-label="Suggested groups">
        {result.groups.map((group, index) => <li key={group.group_id}>
          <div className="sb-face-toolbar">
            <strong>Group {index + 1}</strong>
            <span>{group.members.length} similar {group.members.length === 1 ? "face" : "faces"}</span>
            {group.members.map(member => {
              const selected = picked?.face_id === member.face_id && picked.item_id === member.item_id;
              return <button key={`${member.item_id}.${member.face_id}`} type="button" aria-pressed={selected}
                {...faceReadAction(`group-member.${member.face_id}`)}
                onClick={() => setPicked(selected ? undefined : member)}>{pictureLabel(member.item_id)}</button>;
            })}
          </div>
        </li>)}
      </ol> : <p>{result.status === "incomplete" ? "Refresh the excluded pictures before comparing the whole selection." :
        "No unnamed groups in the available evidence."}</p>}
      {result.excluded.length > 0 && <ul className="sb-face-list" aria-label="Pictures left out">
        {result.excluded.map(row => <li key={row.item_id}>{pictureLabel(row.item_id)} · {excludedLabels[row.reason] ?? row.reason}</li>)}
      </ul>}
      {picked && <FaceReviewPicture key={`${picked.item_id}.${picked.face_id}`} item={picked}
        groupMark={{ id: picked.face_id, region: picked.region, selected: true, label: pictureLabel(picked.item_id),
          sourceRevision: picked.source_revision }} />}
    </>}
  </section>;
}
