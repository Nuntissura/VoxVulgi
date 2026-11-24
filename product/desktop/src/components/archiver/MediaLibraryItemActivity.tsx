import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";

type ItemJob = { id: string; job_type: string; status: string; created_at_ms: number };
type Activity = { kind: "loading" } | { kind: "ready"; jobs: ItemJob[] } | { kind: "error"; message: string };

export function MediaLibraryItemActivity({ itemId }: { itemId: string }) {
  const [activity, setActivity] = useState<Activity>({ kind: "loading" });
  useEffect(() => {
    let current = true;
    void invoke<ItemJob[]>("jobs_list_for_item", { itemId, limit: 20, offset: 0 })
      .then((jobs) => { if (current) setActivity({ kind: "ready", jobs }); })
      .catch((error: unknown) => { if (current) setActivity({ kind: "error", message: String(error) }); });
    return () => { current = false; };
  }, [itemId]);

  return <section aria-label="Recent item jobs">
    <h5>Recent jobs</h5>
    {activity.kind === "loading" && <p role="status">Loading jobs…</p>}
    {activity.kind === "error" && <p role="alert">Could not load jobs: {activity.message}</p>}
    {activity.kind === "ready" && (activity.jobs.length === 0 ? <p>No jobs linked to this item.</p> :
      <ul>{activity.jobs.map((job) => <li key={job.id}>
        {job.job_type.replace(/_/g, " ")} · {job.status} · {new Date(job.created_at_ms).toLocaleString()}
      </li>)}</ul>)}
  </section>;
}
