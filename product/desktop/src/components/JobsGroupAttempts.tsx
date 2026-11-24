import { useCallback, useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { usePagedRows } from "../lib/usePagedRows";
import { usePublishVisibleJobs } from "../lib/jobsVisibleContext";
import { VirtualCollection } from "./VirtualCollection";

export function JobsGroupAttempts<T extends { id: string }>({ queryKey, query, visible, renderJob, onVisibleRows }: {
  queryKey: string; query: Record<string, unknown>; visible: boolean;
  renderJob: (job: T) => ReactNode;
  onVisibleRows: (key: string, jobs: T[]) => void;
}) {
  const loadPage = useCallback(async (offset: number, limit: number) => {
    const page = await invoke<{ jobs: T[]; filtered_total: number }>("jobs_search_page", { ...query, offset, limit });
    return { items: page.jobs, total: page.filtered_total };
  }, [queryKey]);
  const rows = usePagedRows({ queryKey, enabled: visible, pageSize: 100, loadPage });
  const [range, setRange] = useState<[number, number]>([0, 10]);
  const onRangeChange = useCallback((start: number, end: number) => {
    rows.ensureRange(start, end);
    setRange(current => current[0] === start && current[1] === end ? current : [start, end]);
  }, [rows.ensureRange]);
  usePublishVisibleJobs({ queryKey, loadedRows: rows.loadedItems, getItem: rows.getItem, total: rows.total, range, visible, publish: onVisibleRows });
  const refresh = rows.refresh;
  useEffect(() => {
    if (!visible) return;
    const timer = setInterval(() => refresh({ preserveRange: true }), 5000);
    return () => clearInterval(timer);
  }, [visible, refresh]);
  return <>
    {rows.error && <p role="alert">{rows.error} <button type="button" onClick={rows.retry}>Retry loading attempts</button></p>}
    <VirtualCollection totalCount={rows.total} getItem={rows.getItem} onRangeChange={onRangeChange}
      resetKey={queryKey} label="Group attempts" testId="jobs-group-attempts" estimateSize={120} height="min(45vh, 460px)"
      loading={rows.loading} enabled={visible} getItemKey={job => job.id}
      renderItem={job => <table className="jobs-virtual-table"><tbody>{renderJob(job)}</tbody></table>} />
  </>;
}
