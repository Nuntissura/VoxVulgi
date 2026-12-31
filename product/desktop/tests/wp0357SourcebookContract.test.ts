import { outsideCalendarKeyFocus } from "./wp0379TabFocus.ts";
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
function sourceFiles(...parts: string[]): Array<{ path: string; text: string }> {
  const root = join(desktop, ...parts);
  return readdirSync(root).flatMap((name) => {
    const path = join(root, name);
    if (statSync(path).isDirectory()) return sourceFiles(...parts, name);
    return /\.(tsx?|css)$/.test(name) ? [{ path, text: readFileSync(path, "utf8") }] : [];
  });
}
const sourcebookFiles = [...sourceFiles("src", "features", "sourcebook"), ...sourceFiles("src", "shared")];

test("Sourcebook and shared files stay off the Media Library page, base64 tiles and backend events", () => {
  assert.ok(sourcebookFiles.length >= 10);
  for (const { path, text } of sourcebookFiles) {
    assert.doesNotMatch(text, /LibraryPage/, `${path} must not import LibraryPage`);
    // WP-0362 (VV-0362-TD-040): a pasted picture attachment travels through the registry as base64 parts (data_base64); tiles still load through vvtile.
    const attachments = /(calendarApi\.ts|EventAttachments\.tsx)$/.test(path);
    assert.doesNotMatch(attachments ? text.replace(/data_base64|toBase64|fromBase64|base64 parts/g, "") : text, /library_thumbnail_data_url|base64|data:image/, `${path} must load tiles through vvtile`);
    assert.doesNotMatch(text, /@tauri-apps\/api\/event/, `${path} must not subscribe to backend events`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, path);
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card/, `${path} must not use card UI`);
    assert.doesNotMatch(outsideCalendarKeyFocus(path, text), /\.focus\(|scrollIntoView|\.scrollTo\(/, `${path} must not move focus or scroll on its own`);
  }
});

test("App.tsx registers the page between Media Library and Jobs and waits for settled tiles in both snapshot paths", () => {
  const app = read("src", "App.tsx");
  const media = app.indexOf('data-agent-action-id="navigation.media_library"');
  const sourcebook = app.indexOf('data-agent-action-id="navigation.sourcebook" data-agent-effect-class="read_only"');
  const jobs = app.indexOf('data-agent-action-id="navigation.jobs"');
  assert.ok(media > 0 && media < sourcebook && sourcebook < jobs);
  assert.match(app, /\|\s*"sourcebook"/);
  assert.match(app, /case "sourcebook":/);
  assert.match(app, /sourcebook: <SourcebookPage visible=\{page === "sourcebook"\} \/>/);
  assert.match(app, /import\("\.\/features\/sourcebook\/SourcebookPage"\)/);
  assert.match(app, /gallery_tiles: window\.__voxVulgiGalleryTiles\?\.\(\) \?\? null/);
  const global = app.slice(app.indexOf("window.__voxVulgiRequestSnapshot = async"), app.indexOf("window.__voxVulgiNavigate ="));
  const listener = app.slice(app.indexOf('"agent-snapshot-request"'), app.indexOf('"agent-dump-request"'));
  for (const path of [global, listener]) {
    const wait = path.indexOf("await waitForGalleryTilesSettled(GALLERY_SNAPSHOT_SETTLE_MS)");
    assert.ok(wait > 0 && wait < path.indexOf("captureVisualDebuggerCanvas()"), "the settle wait runs before capture");
    assert.match(path, /if \(isGalleryPageCurrentOrPending\(\)\)/, "the wait also covers a selected page whose code is still loading");
  }
  assert.match(app, /className=\{page === "sourcebook" \? "active" : ""\}\s+data-agent-action-id="navigation\.sourcebook"/, "the pending check reads the active Sourcebook button");
  const settled = read("src", "shared", "tiles", "tilesSettled.ts");
  assert.match(settled, /SOURCEBOOK_NAVIGATION_ACTIVE = '\[data-agent-action-id="navigation\.sourcebook"\]\.active'/);
  const capture = app.slice(app.indexOf("function captureVisualDebuggerCanvas()"), app.indexOf("const DiagnosticsPage = lazy"));
  assert.doesNotMatch(capture, /waitForGalleryTilesSettled|useCORS/, "captureVisualDebuggerCanvas itself is unchanged");
});

test("the viewer renders into the app shell, outside the scrolling content, so snapshots and the screen show all of it", () => {
  const page = read("src", "features", "sourcebook", "SourcebookPage.tsx");
  assert.match(page, /closest<HTMLElement>\("\.app-shell"\)/);
  assert.match(page, /createPortal\(<Viewer gallery=\{gallery\} \/>, viewerHost\)/);
  const css = read("src", "features", "sourcebook", "sourcebook.css");
  const viewer = css.slice(css.indexOf(".sb-viewer {"), css.indexOf("}", css.indexOf(".sb-viewer {")));
  assert.match(viewer, /position: fixed;/);
  assert.match(viewer, /inset: 0;/);
  assert.match(viewer, /z-index: 50;/, "above the top bar and content (z-index 1)");
  assert.match(read("src", "App.css"), /\.topbar,\s*\.content \{\s*position: relative;\s*z-index: 1;/);
});

test("the manual has exactly one plain-text Sourcebook gallery topic for operators and agents", () => {
  const manual = JSON.parse(read("src", "lib", "agentManual.json"));
  const topics = manual.topics.filter((topic: { title: string }) => topic.title === "Sourcebook: gallery");
  assert.equal(topics.length, 1);
  const body: string = topics[0].body;
  for (const needle of ["sourcebook", "sb-gallery-grid", "settled", "Gallery tile cache", "Open in your player"]) assert.ok(body.includes(needle), needle);
  assert.doesNotMatch(body, /<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text, no HTML or Markdown");
});

test("tiles use the vvtile scheme through fetch and blob URLs only", () => {
  const loader = read("src", "shared", "tiles", "tileLoader.ts");
  const url = read("src", "shared", "tiles", "tileUrl.ts");
  assert.match(url, /convertFileSrc\("", TILE_SCHEME\)/);
  assert.match(url, /TILE_SCHEME = "vvtile"/);
  assert.match(loader, /createObjectURL/);
  assert.match(loader, /revokeObjectURL/);
  assert.match(loader, /AbortController/);
  for (const { path, text } of sourcebookFiles) assert.doesNotMatch(text, /invoke\([^)]*thumbnail/, path);
});
