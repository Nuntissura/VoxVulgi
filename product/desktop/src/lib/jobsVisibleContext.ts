import { useEffect, useMemo } from "react";

export function rowsInRange<T>(getItem: (index: number) => T | undefined, total: number, start: number, end: number): T[] {
  const rows: T[] = [];
  for (let index = Math.max(0, start); index <= Math.min(total - 1, end); index += 1) {
    const row = getItem(index);
    if (row !== undefined) rows.push(row);
  }
  return rows;
}

export function usePublishVisibleJobs<T>({ queryKey, loadedRows, getItem, total, range, visible, publish }: {
  queryKey: string; loadedRows: T[]; getItem: (index: number) => T | undefined; total: number;
  range: [number, number]; visible: boolean; publish: (key: string, rows: T[]) => void;
}) {
  const displayed = useMemo(() => visible ? rowsInRange(getItem, total, ...range) : [], [loadedRows, getItem, total, range, visible]);
  useEffect(() => { publish(queryKey, displayed); }, [queryKey, displayed, publish]);
  useEffect(() => () => { publish(queryKey, []); }, [queryKey, publish]);
}

type ContextJob = { id: string; item_id: string | null; status: string; started_at_ms: number | null; finished_at_ms: number | null; attempt_no?: number; target_title?: string | null };
export function visibleJobContextRequests(jobs: ContextJob[]) {
  const revisions = new Map<string, string[]>();
  for (const job of jobs) {
    const id = job.item_id?.trim();
    if (!id) continue;
    const revision = JSON.stringify([job.id, job.status, job.started_at_ms, job.finished_at_ms, job.attempt_no, job.target_title]);
    const existing = revisions.get(id);
    if (existing) existing.push(revision); else revisions.set(id, [revision]);
  }
  return [...revisions].map(([id, values]) => ({ id, revision: JSON.stringify(values.sort()) }));
}

export type CanonicalSourceCounts = { running: number; queued: number; succeeded: number; failed: number; canceled?: number };
export function canonicalJobSourceCounts(sourceId: string, singleSourceId: string, subscriptions: Record<string, CanonicalSourceCounts>, singles?: CanonicalSourceCounts | null) {
  const source = sourceId === singleSourceId ? singles : subscriptions[sourceId];
  return source ? { running: source.running, queued: source.queued, succeeded: source.succeeded, failed: source.failed + (source.canceled ?? 0) } : null;
}
