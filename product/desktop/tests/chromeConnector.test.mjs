import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { youtubeCookieExport } from "../src-tauri/resources/chrome_youtube_connector/cookies.js";

const asset = (name) => new URL(`../src-tauri/resources/chrome_youtube_connector/${name}`, import.meta.url);
const cookie = (overrides = {}) => ({ domain: ".youtube.com", name: "SID", value: "test-session", path: "/", session: true, secure: true, httpOnly: true, ...overrides });

test("YouTube-only export keeps required session semantics and strips unrelated/expired/partitioned cookies", () => {
  const result = JSON.parse(youtubeCookieExport([
    cookie(), cookie({ name: "SAPISID", session: false, expirationDate: 200 }),
    cookie({ domain: "www.youtube.com", name: "other", hostOnly: true }),
    cookie({ domain: ".google.com" }), cookie({ domain: "evilyoutube.com" }),
    cookie({ domain: "youtube.com.evil.test" }), cookie({ expirationDate: 99, session: false }),
    cookie({ partitionKey: { topLevelSite: "https://youtube.com" } }), cookie({ value: "" }),
  ], 100));
  assert.equal(result.length, 3);
  assert.equal(result[0].httpOnly, true);
  assert.equal(result[0].session, true);
  assert.equal(result[1].expirationDate, 200);
  assert.equal(result[2].hostOnly, true);
  assert.equal(result[2].path, "/");
  assert.ok(result.every((row) => !("storeId" in row) && !("partitionKey" in row)));
  assert.throws(() => youtubeCookieExport([cookie({ name: "PREF" })]), /No signed-in YouTube session/);
  assert.throws(() => youtubeCookieExport([]), /No signed-in YouTube session/);
});

test("Manifest grants only YouTube cookie reads with no background or injection surface", async () => {
  const manifest = JSON.parse(await readFile(asset("manifest.json"), "utf8"));
  assert.equal(manifest.manifest_version, 3);
  assert.deepEqual(manifest.permissions, ["cookies"]);
  assert.deepEqual(manifest.host_permissions, ["https://*.youtube.com/*"]);
  for (const field of ["background", "content_scripts", "externally_connectable", "optional_permissions", "optional_host_permissions"]) assert.equal(manifest[field], undefined);
  assert.match(manifest.content_security_policy.extension_pages, /connect-src 'none'/);
  assert.equal(manifest.incognito, "not_allowed");
});

test("Popup reads only after explicit click; failures never echo browser secrets", async () => {
  const source = (await readFile(asset("popup.js"), "utf8")).replace(/^import .*;\s*/, "");
  const button = { disabled: false, addEventListener: (_, fn) => { button.click = fn; } };
  const status = { textContent: "" };
  let reads = 0, downloads = 0;
  let fail = false;
  const context = { youtubeCookieExport, Blob, Date, setTimeout: (fn) => fn(),
    URL: { createObjectURL: () => "blob:local", revokeObjectURL: () => {} },
    document: { getElementById: (id) => id === "export" ? button : status, createElement: () => ({ click: () => { downloads++; } }) },
    chrome: { cookies: { getAll: async (filter) => { assert.equal(filter.domain, "youtube.com"); reads++; if (fail) throw new Error("SECRET_COOKIE"); return [cookie()]; } } },
  };
  vm.runInNewContext(source, context);
  assert.equal(reads, 0);
  await button.click();
  assert.equal(reads, 1); assert.equal(downloads, 1); assert.equal(button.disabled, false);
  assert.match(status.textContent, /has not been verified/);
  fail = true;
  await button.click();
  assert.equal(downloads, 1); assert.equal(button.disabled, false);
  assert.doesNotMatch(status.textContent, /SECRET_COOKIE/);
  assert.match(status.textContent, /Could not export/);
});
