import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

function blockAfter(source: string, marker: string, end: string): string {
  const start = source.indexOf(marker);
  assert.notEqual(start, -1, `missing ${marker}`);
  const stop = source.indexOf(end, start);
  assert.notEqual(stop, -1, `missing end of ${marker}`);
  return source.slice(start, stop);
}

const noneSignInCamel = /authCookie:\s*null,[\s\S]*useBrowserCookies:\s*false,\s*browserCookieSource:\s*null,/;
const noneSignInSnake = /use_browser_cookies:\s*false,\s*browser_cookie_source:\s*null,/;

test("archiver page offers no browser or pasted sign-in; Options sign-in is the only way", () => {
  const librarySource = readRepoFile("src", "pages", "LibraryPage.tsx");

  for (const gone of [
    "browserCookieSourceOptions",
    "DEFAULT_BROWSER_COOKIE_SOURCE",
    "instagramBatchAuthCookie",
    "instagramBatchUseBrowserCookies",
    "instagramSubscriptionUseBrowserCookies",
    "tiktokBatchUseBrowserCookies",
    "tiktokSubscriptionUseBrowserCookies",
    "instagram_batch_use_browser_cookies",
    "instagram_batch_browser_cookie_source",
    "instagram_subscription_use_browser_cookies",
    "instagram_subscription_browser_cookie_source",
    "Use browser sign-in",
    "Use browser cookies",
    "profile-specific browser sign-in",
    "Paste your saved Instagram sign-in",
    "connected browser",
    '<option value="firefox">',
  ]) {
    assert.equal(librarySource.includes(gone), false, `archiver page must not contain ${gone}`);
  }

  assert.match(
    librarySource,
    /The Instagram sign-in from <strong>Options &rarr; Instagram Archiver<\/strong> is used for every profile\./,
  );
});

test("Instagram and TikTok enqueue and subscription saves always send no sign-in", () => {
  const librarySource = readRepoFile("src", "pages", "LibraryPage.tsx");

  assert.match(blockAfter(librarySource, '"jobs_enqueue_instagram_batch"', "});"), noneSignInCamel);
  assert.match(blockAfter(librarySource, '"jobs_enqueue_tiktok_batch"', "});"), noneSignInCamel);
  assert.match(
    blockAfter(librarySource, "const payload: InstagramSubscriptionUpsert = {", "};"),
    noneSignInSnake,
  );
  assert.match(
    blockAfter(librarySource, "const payload: TiktokSubscriptionUpsert = {", "};"),
    noneSignInSnake,
  );

  const editInstagram = blockAfter(librarySource, "function editInstagramSubscription(", "async function saveInstagramSubscription");
  const editTiktok = blockAfter(librarySource, "function editTiktokSubscription(", "async function saveTiktokSubscription");
  for (const editor of [editInstagram, editTiktok]) {
    assert.doesNotMatch(editor, /use_browser_cookies|browser_cookie_source/);
  }
});
