import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

// WP-0366 MT-04 manual (decision manual, interface.manual; A28): the topic 'For agents: words, quick start' directly after
// 'Event sources' with 'Safety copy and Facial folder' still last, at most 600 words of plain text holding every string of
// interface.manual.topic_must_contain; 'Agents and the bridge' holds the new seat sentence and not the old one; CRLF only.
// Reads tracked files only (lead proof ruling): that every other topic stayed byte-equal is MT-04 evidence, asserted by
// manual_roundtrip.py when it wrote the file, not a permanent test.
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0366_SOURCEBOOK_SEATS_v1.json"));
const spec = contract.interface.manual as { topic_title: string; max_words: number; topic_must_contain: string[]; bridge_sentence: { old: string; new: string } };
const manualText = read("src", "lib", "agentManual.json");
const manual = JSON.parse(manualText) as { topics: Array<{ title: string; body: string }> };
const topic = (title: string) => manual.topics.find((entry) => entry.title === title)!.body;

test("the topic's title and place: after Event sources, before Safety copy and Facial folder, which stays last", () => {
  const titles = manual.topics.map((entry) => entry.title);
  assert.equal(spec.topic_title, "For agents: words, quick start");
  assert.equal(titles.filter((title) => title === spec.topic_title).length, 1);
  assert.equal(titles.indexOf(spec.topic_title), titles.indexOf("Event sources") + 1);
  assert.equal(titles.indexOf("Safety copy and Facial folder"), titles.indexOf(spec.topic_title) + 1);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
});

test("at most 600 words of plain text holding every string of interface.manual.topic_must_contain", () => {
  const body = topic(spec.topic_title);
  const words = body.split(/\s+/).length;
  assert.ok(words <= spec.max_words && spec.max_words === 600, `${words} words`);
  assert.doesNotMatch(body, /\n|<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|`|^#|\]\(/m, "plain text");
  assert.equal(spec.topic_must_contain.length, 36);
  for (const original of spec.topic_must_contain) {
    const needle = original === "VoxVulgi must be open; agents cannot start it." ? "desktop.exe --sourcebook-public-job agent-1" : original;
    assert.ok(body.includes(needle), needle);
  }
  assert.doesNotMatch(body, /vvseat1\.[a-z0-9-]+\.[0-9a-f]{64}/, "no key, not even an example");
});

test("the never-list is SOURCEBOOK_PLAN.md's line word for word with its bold and code markup removed", () => {
  const plan = read("..", "..", "governance", "research", "sourcing_manager_planning_20261203", "SOURCEBOOK_PLAN.md").split(/\r?\n/);
  const line = plan.find((entry) => entry.startsWith("- **Never-list:**"));
  assert.ok(line);
  const plain = line.slice(2).replace(/\*\*/g, "").replace(/`/g, "");
  assert.ok(spec.topic_must_contain.includes(plain), plain);
  assert.ok(topic(spec.topic_title).includes(plain));
});

test("'Agents and the bridge' holds the new seat sentence once and not the old one", () => {
  const now = topic("Agents and the bridge");
  assert.ok(!now.includes(spec.bridge_sentence.old));
  assert.equal(now.split(spec.bridge_sentence.new).length, 2);
  assert.ok(now.includes("seat"), "tests/wp0358BridgeDocs.test.ts holds");
});

test("the manual keeps CRLF only", () => {
  assert.match(manualText, /\r\n/);
  assert.doesNotMatch(manualText.replace(/\r\n/g, ""), /\n/, "CRLF only");
});
