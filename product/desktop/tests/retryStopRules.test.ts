// WP-0354 K1 to K8: what the window and the agent surface say about waits, retries and stops.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { subscriptionWaitText } from "../src/components/archiver/SubscriptionWaitLine";
import { subscriptionStopNotice } from "../src/components/archiver/SubscriptionStopButton";
import { cancelJobLabel } from "../src/lib/downloadActivity";
import { jobWaitText } from "../src/lib/jobWaitText";
import { deleteLibraryFiles, libraryDeleteRequest, type LibraryDeletePlan } from "../src/lib/libraryDeleteQuestion";

const root = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(root, ...parts), "utf8").replaceAll("\r\n", "\n");

test("a failing or stopped subscription says why it waits and when it is tried again", () => {
  const now = 1_800_000_000_000;
  const sub = { consecutive_failures: 0, next_allowed_refresh_at_ms: null };
  assert.equal(subscriptionWaitText(sub, now), null);
  assert.equal(subscriptionWaitText({ ...sub, consecutive_failures: 1 }, now), "The last check did not finish.");
  const waiting = subscriptionWaitText({ consecutive_failures: 2, attention_reason: "YouTube asks for a sign-in.", next_allowed_refresh_at_ms: now + 60_000 }, now);
  assert.match(waiting ?? "", /^YouTube asks for a sign-in\. Next automatic try: .+\.$/);
  assert.match(subscriptionWaitText({ consecutive_failures: 2, next_allowed_refresh_at_ms: now - 1 }, now) ?? "", /The next automatic try is due\.$/);
  for (const code of ["repair_youtube_provider", "youtube_authentication_required", "some_unknown_code"]) {
    const text = subscriptionWaitText({ ...sub, consecutive_failures: 1, attention_reason: code }, now) ?? "";
    assert.ok(text.length > 10 && !text.includes("_"), text);
  }
  assert.equal(subscriptionWaitText({ ...sub, attention_reason: "Archive storage requires operator remediation" }, now), "Archive storage requires operator remediation.");
  assert.match(subscriptionWaitText({ ...sub, stopped_at_ms: now }, now) ?? "", /^Stopped on .+All files and metadata are kept\.$/);
});

test("a queued or failed job says what it waits for, never a code", () => {
  const now = 1_800_000_000_000;
  assert.equal(jobWaitText({ status: "queued" }, now), null);
  assert.equal(jobWaitText({ status: "running", wait_reason: "subscription_stopped" }, now), null);
  for (const reason of ["subscription_stopped", "subscription_paused", "subscription_deleted", "subscription_new_code"]) {
    const text = jobWaitText({ status: "queued", wait_reason: reason }, now) ?? "";
    assert.match(text, /^Waiting/);
    assert.ok(!text.includes("_"), text);
  }
  assert.match(jobWaitText({ status: "failed", auto_retry_not_before_ms: now + 60_000 }, now) ?? "", /^Next automatic try: /);
  assert.equal(jobWaitText({ status: "failed", auto_retry_not_before_ms: now - 1 }, now), "The next automatic try is due.");
  for (const ended of ["removed", "library_record", "source_gone", "explicit_output", "new_code"]) {
    assert.match(jobWaitText({ status: "failed", auto_retry_class: `ended:${ended}` }, now) ?? "", /^Not tried again/);
  }
  assert.match(jobWaitText({ status: "failed", auto_retry_class: "ended:source_check" }, now) ?? "", /^Tried again with the next check/);
  assert.match(jobWaitText({ status: "failed", auto_retry_not_before_ms: now + 60_000, wait_reason: "sign_in_needed" }, now) ?? "", /^Needs a YouTube sign-in: connect YouTube in Options\. Next automatic try: /);
  // Every reason of the engine is a sentence of the window, word for word.
  const engine = read("..", "engine", "src", "surreal_desktop_migrated_retry.rs");
  const reasons = [...engine.matchAll(/^    \("([a-z_]+)", "([^"]+)"\),$/gm)];
  assert.equal(reasons.length, 10);
  for (const [, code, text] of reasons) {
    assert.equal(jobWaitText({ status: "failed", auto_retry_class: `ended:${code}` }, now), `Not tried again: ${text}.`);
    assert.equal(jobWaitText({ status: "queued", wait_reason: `migrated_${code}` }, now), `Cannot start: ${text}. Cancel it to add it again.`);
  }
  for (const code of ["removed", "library_record", "other_job", "new_code"]) {
    const text = jobWaitText({ status: "queued", wait_reason: `migrated_${code}` }, now) ?? "";
    assert.match(text, /^Cannot start: [a-z ]+\. Cancel it to add it again\.$/);
  }
  assert.deepEqual(["download_direct_url", "download_image_batch", "tiktok_subscription_refresh_v1", "instagram_single_discovery_v1", "asr_local"].map(cancelJobLabel),
    ["Cancel download", "Cancel download", "Cancel check", "Cancel check", "Cancel job"]);
  assert.equal(jobWaitText({ status: "failed" }, now), null);
  assert.equal(jobWaitText({ status: "canceled", auto_retry_not_before_ms: now }, now), null);
  const jobs = read("src", "pages", "JobsPage.tsx");
  assert.match(jobs, /data-testid=\{`job-wait-\$\{job\.id\}`\}/);
  // The list the operator sees first, on Jobs and on every lane.
  const activity = read("src", "components", "DownloadActivity.tsx");
  assert.match(activity, /const waitText = jobWaitText\(job\);[\s\S]*data-testid=\{`activity-wait-\$\{job\.id\}`\}>\{waitText\}/);
});

test("Stop and Resume are the same visible action on all four lanes", () => {
  const library = read("src", "pages", "LibraryPage.tsx");
  const images = read("src", "components", "archiver", "ImageSubscriptions.tsx");
  for (const lane of ["youtube", "instagram", "tiktok"]) {
    assert.match(library, new RegExp(`<SubscriptionStopButton lane="${lane}" id=\\{sub\\.id\\}[^\\n]*stopped=\\{Boolean\\(sub\\.stopped_at_ms\\)\\}`), lane);
  }
  assert.match(images, /<SubscriptionStopButton lane="image" id=\{row\.id\}[^\n]*stopped=\{Boolean\(row\.stopped_at_ms\)\}/);
  assert.equal((library.match(/<SubscriptionWaitLine sub=\{sub\}/g) ?? []).length, 3);
  assert.match(images, /<SubscriptionWaitLine sub=\{row\}/);
  assert.match(read("src", "components", "archiver", "youtubeSubscriptionStatus.ts"), /if \(source\.stopped_at_ms \|\| !source\.active\) return "stopped";/);
  const button = read("src", "components", "archiver", "SubscriptionStopButton.tsx");
  assert.match(button, /setSubscriptionStopped\(lane, id, title, !stopped\)/);
  assert.match(button, /invoke<StopReceipt>\("subscription_set_stopped", \{ provider: lane, id, stopped \}\)/);
  assert.match(button, /data-agent-effect-class="reversible_state_change"/);
  assert.doesNotMatch(button + read("src", "components", "archiver", "SubscriptionWaitLine.tsx"), /className="card"/);
  assert.equal(subscriptionStopNotice("A", { stopped: true, waiting_jobs: 2, released_jobs: 0 }),
    "Stopped A. 2 queued jobs wait until you restart it. What is running finishes. All files and metadata are kept.");
  assert.equal(subscriptionStopNotice("A", { stopped: false, waiting_jobs: 0, released_jobs: 1 }), "Restarted A. 1 waiting job continues.");
});

test("the bridge stops and resumes every lane with the window's own action", () => {
  const bridge = read("src-tauri", "src", "surreal_desktop_bridge.rs");
  const mode = read("src-tauri", "src", "surreal_desktop_mode.rs");
  for (const lane of ["youtube", "instagram", "tiktok", "image"]) {
    for (const action of ["stop", "resume"]) {
      assert.ok(bridge.includes(`"${lane}_subscriptions_${action}"`), `${lane} ${action}`);
    }
  }
  assert.match(bridge, /store\.desktop_set_subscription_stopped\(\s*provider, input\["id"\]\.as_str\(\)\.ok_or\("Provide exact subscription ID"\)\?,\s*command\.ends_with\("_stop"\), "assistant",/);
  assert.match(mode, /store\.desktop_set_subscription_stopped\(&provider, &id, stopped, "operator"\)/);
  assert.match(mode, /self::subscription_set_stopped,/);
});

test("removing videos from downloads works on the Instagram and TikTok lanes too", () => {
  const library = read("src", "pages", "LibraryPage.tsx");
  for (const service of ["instagram", "tiktok"]) {
    assert.ok(library.includes("<SubscriptionMedia key={`${sub.id}-videos`} service=\"" + service + "\""), service);
    assert.ok(library.includes("data-agent-action-id={`subscriptions." + service + ".videos.${sub.id}`}"), service);
  }
  const media = read("src", "components", "archiver", "SubscriptionMedia.tsx");
  for (const command of ["playlist_exclusion_page", "playlist_exclusion_matching_ids", "playlist_exclude_selected", "playlist_restore_selected"]) {
    assert.match(media, new RegExp(`"${command}", [{] service, subscriptionId`), command);
  }
  assert.match(library, /invoke<boolean>\("downloads_allow_again", \{ url: row\.url \}\)/);
  const bridge = read("src-tauri", "src", "surreal_desktop_bridge.rs");
  for (const command of ["subscription_videos_exclude", "subscription_videos_restore", "downloads_allow_again", "subscription_videos_page"]) {
    assert.equal((bridge.match(new RegExp(`"${command}"`, "g")) ?? []).length, 2, `${command} is listed and served`);
  }
  // No fixed provider is left in the removal checks of the engine.
  const engine = (name: string) => readFileSync(join(root, "..", "engine", "src", name), "utf8");
  for (const name of ["surreal_trial_jobs.rs", "surreal_trial_work_store.rs", "surreal_desktop_downloads.rs",
    "surreal_trial_provider_index.surql", "surreal_parity_runtime_settings.rs"]) {
    assert.doesNotMatch(engine(name), /playlist_exclusion[^;]{0,120}service\s*=\s*'youtube'/, name);
  }
});

test("a delete says how many files are on network storage and confirms that they are deleted there for good", () => {
  const ids = (count: number) => Array.from({ length: count }, (_, index) => `item-${index}`);
  const ask = (total: number, network: number, permanent: boolean) => libraryDeleteRequest(ids(total),
    { requested: total, local: total - network, network: ids(network), unknown: [], shared: [] }, permanent).question;
  assert.match(ask(3, 0, false), /^Move 3 selected media files to the OS Recycle Bin\?/);
  assert.match(ask(1, 1, false), /^Permanently delete 1 selected media file\? It is on network storage, which has no Recycle Bin, and is deleted there for good\./);
  assert.match(ask(5, 2, false), /^Move 3 selected local files to the OS Recycle Bin and permanently delete 2 on network storage\?.*deleted there for good\./);
  assert.match(ask(5, 2, true), /^Permanently delete 5 selected media files\?.*2 of them are on network storage/);
  for (const question of [ask(2, 0, false), ask(2, 1, false), ask(2, 2, true)]) {
    assert.match(question, /never downloads them again by itself\.$/);
  }
  const library = read("src", "pages", "LibraryPage.tsx");
  assert.ok(library.includes("await deleteLibraryFiles({"), "the window deletes only through the checked path");
  assert.ok(!library.includes('"library_file_delete"'));
  assert.ok(read("src", "components", "archiver", "FileDeletionResults.tsx").includes('"network_delete_not_confirmed"'));
  // An agent can open and cancel the question; only the operator's click confirms it.
  const dialog = read("src", "components", "InWindowQuestion.tsx");
  assert.match(dialog, /data-agent-action-id="library\.delete-question\.cancel"/);
  assert.match(dialog, /<button type="button" onClick=\{\(\) => onAnswer\(true\)\}>/);
  // No agent command deletes media files.
  assert.doesNotMatch(read("src-tauri", "src", "surreal_desktop_bridge.rs"), /desktop_delete_library_files|library_file_delete/);
});

test("a delete names what is on network storage, deletes nothing of unknown location, and asks again for what turned up there", async () => {
  type Call = { command: string; args: any };
  const run = async (plans: LibraryDeletePlan[], answers: boolean[], outcome: (id: string, confirmed: string[], round: number) => string, mode: "trash" | "permanent" = "trash") => {
    const calls: Call[] = [];
    const questions: string[] = [];
    let round = -1;
    const result = await deleteLibraryFiles({
      itemIds: ["net", "away", "disk", "moves"], mode,
      ask: async ({ question }) => { questions.push(question); return answers.shift() ?? false; },
      call: async (command, args: any) => {
        calls.push({ command, args });
        if (command === "library_file_delete_plan") { round += 1; return plans[round] as any; }
        const results = args.itemIds.map((item_id: string) => ({ item_id, title: null, media_path: null, message: "", outcome: outcome(item_id, args.networkConfirmedItemIds, round) }));
        const count = (name: string) => results.filter((entry: any) => entry.outcome === name).length;
        return { mode, requested: results.length, deleted: count("deleted"), already_deleted: 0, failed: results.length - count("deleted"), results } as any;
      },
    });
    return { result, calls, questions, deletes: calls.filter((call) => call.command === "library_file_delete").map((call) => call.args) };
  };
  const plan: LibraryDeletePlan = { requested: 4, local: 2, network: ["net"], unknown: ["away"], shared: ["disk"] };
  const later: LibraryDeletePlan = { requested: 1, local: 0, network: ["moves"], unknown: [], shared: [] };
  const engine = (id: string, confirmed: string[], round: number) => id === "moves" && round === 0 ? "network_delete_not_confirmed" : id === "net" && !confirmed.includes(id) ? "network_delete_not_confirmed" : "deleted";
  for (const mode of ["trash", "permanent"] as const) {
    const { result, questions, deletes } = await run([plan, later], [true, true], engine, mode);
    assert.deepEqual(deletes.map((args) => [args.itemIds, args.networkConfirmedItemIds]), [[["net", "disk", "moves"], ["net"]], [["moves"], ["moves"]]], "never the file of unknown location");
    assert.match(questions[0], /It is not known now where 1 of the selected files is, .*: it is not deleted\./);
    assert.match(questions[0], /1 of these files also belongs to another library record, which loses its file too\./);
    assert.match(questions[1], /^One file was found on network storage only while deleting and was not deleted\./);
    assert.deepEqual([result.deleted, result.failed, result.unknown, result.canceled], [3, 0, 1, false]);
  }
  // The second question is refused: that file stays.
  const refused = await run([plan, later], [true, false], engine);
  assert.deepEqual([refused.result.deleted, refused.result.failed, refused.deletes.length], [2, 1, 1]);
  // Canceled: nothing is sent.
  const canceled = await run([plan], [false], engine);
  assert.deepEqual([canceled.result.canceled, canceled.deletes.length], [true, 0]);
  // Only unknown locations: nothing is asked and nothing is sent.
  const unknown = await run([{ requested: 4, local: 0, network: [], unknown: ["net", "away", "disk", "moves"], shared: [] }], [true], engine);
  assert.deepEqual([unknown.questions.length, unknown.deletes.length, unknown.result.unknown], [0, 0, 4]);
});

test("there is no separate Active switch: a subscription runs or is stopped, and adding it again restarts it", () => {
  const library = read("src", "pages", "LibraryPage.tsx");
  const images = read("src", "components", "archiver", "ImageSubscriptions.tsx");
  for (const gone of ["setSubscriptionActive", "setInstagramSubscriptionActive", "setTiktokSubscriptionActive", "<span>Active</span>"]) {
    assert.ok(!library.includes(gone), gone);
  }
  assert.ok(!images.includes("archiver.images.subscription.active"));
  assert.equal((library.match(/Restarted the (?:Instagram |TikTok )?subscription you already had/g) ?? []).length, 3);
  assert.ok(images.includes("Restarted the image source you already had"));
  assert.ok(!library.includes('"Paused"}'), "a subscription shows Active or Stopped");
  const engine = (name: string) => readFileSync(join(root, "..", "engine", "src", name), "utf8");
  // The only places that end a stop: the restart, adding it again, and setting a deleted source back to normal.
  const stop = engine("surreal_desktop_subscription_stop.rs");
  assert.equal((stop.match(/stopped_at_ms = NULL/g) ?? []).length, 1);
  assert.match(stop, /UPDATE \{table\} SET stopped_at_ms = \$now, stopped_by = 'existing_setting'/);
  for (const name of ["surreal_trial_providers.rs", "surreal_desktop_retry_schedule.rs", "surreal_trial_jobs.rs", "surreal_parity_library.rs",
    "surreal_trial_provider_index.surql", "surreal_trial_images.rs", "surreal_trial_work_store.rs", "surreal_desktop_legacy_refresh.rs"]) {
    assert.doesNotMatch(engine(name), /stopped_at_ms ?= ?NULL[,\s]/, name);
  }
});
