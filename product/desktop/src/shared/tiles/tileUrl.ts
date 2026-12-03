import { convertFileSrc } from "@tauri-apps/api/core";

export const TILE_SCHEME = "vvtile";
export const TILE_TIER = "t480";
export type TilePriority = "view" | "ahead";

/** FNV-1a 32-bit over the UTF-8 bytes of `text`, as 8 lowercase hex digits (WP-0357 interface.tile_scheme.query.v). */
export function fnv1a32(text: string): string {
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) {
    hash ^= byte;
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export function tileBase(): string {
  return convertFileSrc("", TILE_SCHEME);
}

/** The tile URL carries the item id and a hash of its media path, never the path itself. */
export function tileUrl(itemId: string, mediaPath: string, priority: TilePriority, base: string = tileBase()): string {
  return `${base}${TILE_TIER}/${encodeURIComponent(itemId)}?v=${fnv1a32(mediaPath)}&p=${priority}`;
}
