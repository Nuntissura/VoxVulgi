import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

// WP-0367 MT-08 manual (decision manual, interface.manual; A38): the topic 'How Sourcebook fetches' directly after
// 'Sourcebook: gallery' and before 'Notes and hide', at most 600 words of plain text holding every current string of
// interface.manual.topic_must_contain, naming no fixture URL or path; the pinned tail from 'Notes and hide' to
// 'Safety copy and Facial folder' (six earlier tests pin it) is unchanged; CRLF only. Reads tracked files only
// (lead ruling R1): that every other topic stayed byte-equal is MT-08 evidence, asserted by manual_roundtrip.py when it
// wrote the file, not a permanent test.
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0367_SOURCEBOOK_CAPTURE_v1.json"));
const spec = contract.interface.manual as { topic_title: string; position: string; max_words: number; topic_must_contain: string[] };
const manualText = read("src", "lib", "agentManual.json");
const manual = JSON.parse(manualText) as { topics: Array<{ title: string; body: string }> };
const titles = manual.topics.map((entry) => entry.title);
const body = () => manual.topics.find((entry) => entry.title === spec.topic_title)!.body;

test("the topic's title and place: directly after 'Sourcebook: gallery', directly before 'Notes and hide'", () => {
  assert.equal(spec.topic_title, "How Sourcebook fetches");
  assert.equal(spec.position, "directly after 'Sourcebook: gallery', directly before 'Notes and hide'");
  assert.equal(titles.filter((title) => title === spec.topic_title).length, 1);
  assert.equal(titles.indexOf(spec.topic_title), titles.indexOf("Sourcebook: gallery") + 1);
  assert.equal(titles.indexOf("Notes and hide"), titles.indexOf(spec.topic_title) + 1);
});

test("the six earlier last-topic pins still hold: the tail from 'Notes and hide' is unchanged and stays last", () => {
  const tail = ["Notes and hide", "Tags and albums", "Subjects and their books", "Calendar", "Bringing in an old job", "Event sources", "For agents: words, quick start", "Safety copy and Facial folder"];
  assert.deepEqual(titles.slice(titles.indexOf("Notes and hide")), tail);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
  assert.equal(new Set(titles).size, titles.length);
});

test("at most 600 words of plain text holding every current string of interface.manual.topic_must_contain", () => {
  const text = body();
  const words = text.split(/\s+/).length;
  assert.ok(words <= spec.max_words && spec.max_words === 600, `${words} words`);
  assert.doesNotMatch(text, /\n|<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|`|^#|\]\(/m, "plain text");
  assert.equal(spec.topic_must_contain.length, 37);
  const superseded = "In this version Sourcebook fetches only on an isolated test profile with fixture hosts.";
  assert.ok(spec.topic_must_contain.includes(superseded));
  assert.ok(!text.includes(superseded));
  for (const needle of spec.topic_must_contain) {
    if (needle !== superseded) assert.ok(text.includes(needle), needle);
  }
});

test("installed live access requires the operator, stays separate from pause and leaves fetch jobs isolated", () => {
  const text = body();
  for (const needle of [
    "Live access is off by default", "Only the operator can select Enable live access in the installed app",
    "Options > Diagnostics > Sourcebook fetching", "across sites and restarts",
    "Pause fetching stops requests without changing permission", "Cached pages remain available",
    "Only an isolated headless profile can run sourcebook.fetch.start against local fixture hosts",
    "sourcebook.fetch.live", "sourcebook.page.read", "sourcebook.fetch.state", "sourcebook.fetch.pause",
    "sourcebook.site.pace", "sourcebook.sites.list",
  ]) assert.ok(text.includes(needle), needle);
});

test("the topic names no fixture URL, address or path", () => {
  assert.doesNotMatch(body(), /:\/\/|127\.0\.0\.|localhost|fixture_host|wp_runs|build_target|\/agent\/|\.py\b/);
});

test("/agent/manual serves this file, and the manual keeps CRLF only", () => {
  assert.match(read("src-tauri", "src", "agent_control.rs"), /include_str!\("\.\.\/\.\.\/src\/lib\/agentManual\.json"\)/);
  assert.match(manualText, /\r\n/);
  assert.doesNotMatch(manualText.replace(/\r\n/g, ""), /\n/, "CRLF only");
});
