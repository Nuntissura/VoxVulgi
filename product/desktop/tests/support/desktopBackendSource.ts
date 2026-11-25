import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";

const sourceDir = fileURLToPath(new URL("../../src-tauri/src", import.meta.url));

/** One desktop Rust source file, e.g. `surreal_desktop_mode.rs`. */
export function readDesktopRust(name: string): string {
  return readFileSync(join(sourceDir, name), "utf8");
}

/**
 * The whole desktop backend: lib.rs followed by every other top-level Rust source in name order.
 * Since WP-0354 the Tauri commands, startup and agent bridge live in the surreal_desktop_*.rs
 * files, so a contract about "the desktop backend" must read all of them, not lib.rs alone.
 */
export function readDesktopBackendSource(): string {
  const names = readdirSync(sourceDir).filter((name) => name.endsWith(".rs") && name !== "lib.rs").sort();
  return ["lib.rs", ...names].map(readDesktopRust).join("\n");
}

/** The body of one Tauri command, from its `fn name(` to the next command attribute or the end of its file. */
export function desktopCommandBlock(name: string): string {
  for (const file of readdirSync(sourceDir).filter((entry) => entry.endsWith(".rs")).sort()) {
    const source = readDesktopRust(file);
    const start = source.search(new RegExp(`\bfn ${name}\(`));
    if (start < 0) continue;
    const end = source.indexOf("#[tauri::command]", start);
    return source.slice(start, end < 0 ? source.length : end);
  }
  return "";
}
