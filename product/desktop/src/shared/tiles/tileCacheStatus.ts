/** WP-0357 interface.TileCacheStatus. Options > Diagnostics is the only caller of the three tile cache commands. */
export type TileCacheStatus = {
  current_dir: string;
  default_dir: string;
  using_default: boolean;
  exists: boolean;
  cap_bytes: number;
  used_bytes: number;
  tile_count: number;
  index_ready: boolean;
  free_bytes: number | null;
  min_free_bytes: number;
  writing_paused: boolean;
  counters: { hit: number; generated: number; copied: number; uncached: number; no_media: number; failed: number; busy: number };
};

export function formatCacheBytes(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1).replace(/\.0$/, "")} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  if (bytes >= 1e3) return `${Math.round(bytes / 1e3)} KB`;
  return `${bytes} B`;
}

export function tileCacheUsedText(status: TileCacheStatus): string {
  if (!status.index_ready) return `Counting… of ${formatCacheBytes(status.cap_bytes)}`;
  return `${formatCacheBytes(status.used_bytes)} of ${formatCacheBytes(status.cap_bytes)} (${status.tile_count.toLocaleString()} tiles)`;
}

export function tileCacheFreeText(status: TileCacheStatus): string {
  return status.free_bytes === null ? "Unknown" : formatCacheBytes(status.free_bytes);
}

export function tileCachePausedText(status: TileCacheStatus): string | null {
  if (!status.writing_paused) return null;
  if (status.free_bytes !== null && status.free_bytes < status.min_free_bytes) {
    return `Tiles are not saved: less than ${formatCacheBytes(status.min_free_bytes)} free`;
  }
  return "Tiles are not saved: the folder is not available";
}
