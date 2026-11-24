import "./ArchiverWorkspace.css";

export function MediaDestination({ path, hostDownloads, compact = false }: { path: string; hostDownloads?: string; compact?: boolean }) {
  const root = hostDownloads?.replace(/\\/g, "/").replace(/\/+$/, "") ?? "";
  const candidate = path.replace(/\\/g, "/");
  const windows = /^[a-z]:\//i.test(root) || root.startsWith("//");
  const comparedRoot = windows ? root.toLowerCase() : root;
  const comparedPath = windows ? candidate.toLowerCase() : candidate;
  const inHostDownloads = Boolean(root) && (comparedPath === comparedRoot || comparedPath.startsWith(`${comparedRoot}/`));
  if (compact && !inHostDownloads) return null;
  return <span className="media-destination" title={path}>{inHostDownloads && <span className="host-downloads-badge">Host Downloads</span>}{!compact && <span>{path}</span>}</span>;
}
