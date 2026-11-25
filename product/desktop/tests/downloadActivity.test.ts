import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { DownloadFailureStatus } from "../src/components/DownloadFailureStatus.tsx";
import { activityPhaseMessage, activityTitle, activityStage, downloadFailurePresentation, isYoutubeDownloadTrack, parseMediaOutcome, transferPercent, type ActivityRow } from "../src/lib/downloadActivity.ts";
const row: ActivityRow = {job:{id:"one",target_title:null,job_type:"download_direct_url",status:"running",progress:0.7,error:null,params_json:"{}",track:"youtube_single"},live:null};
test("subscription indexing reports its real phase and count without transfer percentage", () => {
  const live = { updated_at_ms: 1, phase: "indexing", title: "Playlist", downloaded_bytes: null, total_bytes: null, speed: null, eta: null, lines: ["123  Indexed 1700 available videos"] };
  const indexing: ActivityRow = {
    ...row,
    job: { ...row.job, job_type: "youtube_subscription_refresh_v1" },
    live,
  };
  assert.equal(activityStage(indexing), "Indexing available media");
  assert.equal(activityPhaseMessage(indexing), "Indexed 1700 available videos");
  assert.equal(transferPercent(indexing.live), null);
  assert.equal(activityStage({ ...indexing, live: { ...live, phase: "resolving_dates" } }), "Checking publication dates before downloading");
});
test("failed media does not claim an automatic retry based on its error wording", () => {
  assert.equal(activityStage({ ...row, job: { ...row.job, status: "failed" } }), "Failed");
  for (const error of ["network timeout", "HTTP Error 429", "database is locked", "unknown fault"]) {
    const outcome = downloadFailurePresentation({ ...row.job, status: "failed", error });
    assert.equal(outcome?.kind, "failure");
    assert.equal(outcome.retryText, null);
    assert.equal(outcome.failure.appWillDo, undefined);
    assert.doesNotMatch(outcome.failure.requirement, /automatically|no action needed/i);
  }
});
test("a durable automatic retry shows its eligibility, last reason and progress", () => {
  const error = "[media-retry:1794400000000:1:2] network timeout\nrequest was interrupted";
  const job = { ...row.job, error, status: "queued" };
  const queued = downloadFailurePresentation(job);
  assert.equal(queued?.kind, "failure");
  assert.match(queued.retryText ?? "", /Automatic retry 1 of 2 scheduled.*Eligible after/);
  assert.equal(queued.reason, "network timeout\nrequest was interrupted");
  assert.equal(queued.failure.label, "Connection problem");
  const running = downloadFailurePresentation({ ...job, status: "running" });
  assert.equal(running?.kind, "failure");
  assert.equal(running.retryText, "Automatic retry 1 of 2 in progress");
  const failed = downloadFailurePresentation({ ...job, status: "failed" });
  assert.equal(failed?.kind, "failure");
  assert.equal(failed.retryText, null);
});
test("failed media shows a stopped retry reason and leaves generic errors provider-neutral", () => {
  const job = { ...row.job, status: "failed", track: "tiktok_single" };
  const stopped = downloadFailurePresentation({ ...job, error: "[media-retry-stopped:unverified] HTTP Error 404" });
  assert.equal(stopped?.kind, "failure");
  assert.match(stopped.retryText ?? "", /Original media could not be verified/);
  assert.equal(stopped.failure.label, "Source could not be found");
  assert.doesNotMatch(stopped.failure.whatHappened, /YouTube|deleted/);
  const exhausted = downloadFailurePresentation({ ...job, error: "[media-retry-stopped:exhausted] request timed out" });
  assert.equal(exhausted?.kind, "failure");
  assert.equal(exhausted.retryText, "Quick automatic retries used up");
  const limited = downloadFailurePresentation({ ...job, error: "HTTP Error 429" });
  assert.equal(limited?.kind, "failure");
  assert.equal(limited.failure.label, "Request limited by the source");
});
test("retry markers reject invalid dates, counts and empty reasons", () => {
  for (const marker of ["[media-retry:0:1:2] error", "[media-retry:9999999999999999:1:2] error", "[media-retry:1794400000000:3:2] error", "[media-retry:1794400000000:1:4] error", "[media-retry:1794400000000:1:2] ", "[media-retry-stopped:unknown] error", "[media-image-partial:0:1] error"]) {
    assert.equal(parseMediaOutcome(marker), null);
  }
});
test("an image crawl reports partial success and the member failure reason", () => {
  const job = { ...row.job, job_type: "download_image_batch", track: "image_archive", status: "succeeded", error: "[media-image-partial:2:7] The image host limited requests." };
  assert.equal(activityStage({ ...row, job }), "Completed with image failures");
  assert.deepEqual(downloadFailurePresentation(job), {
    kind: "partial", status: "Completed with image failures", summary: "2 images failed · 7 saved", reason: "The image host limited requests.",
  });
  const pending = downloadFailurePresentation({ ...job, status: "running", error: "[media-retry:1794400000000:2:2] Image transfer timed out" });
  assert.equal(pending?.kind, "failure");
  assert.match(pending.retryText ?? "", /Automatic retry 2 of 2 scheduled/);
});
test("the YouTube scheduler gate only applies to the canonical YouTube tracks", () => {
  assert.equal(isYoutubeDownloadTrack("youtube_single"), true);
  assert.equal(isYoutubeDownloadTrack("youtube_recurring"), true);
  for (const track of ["other_video", "instagram_single", "tiktok_recurring", "image_archive", null]) {
    assert.equal(isYoutubeDownloadTrack(track), false);
  }
});
test("the shared row displays the actual retry outcome and hides speculative recovery instructions", () => {
  const job = { ...row.job, status: "failed", error: "[media-retry-stopped:exhausted] network timeout" };
  const failed = renderToStaticMarkup(createElement(DownloadFailureStatus, { job }));
  assert.match(failed, /Quick automatic retries used up/);
  assert.match(failed, /Connection problem/);
  assert.match(failed, /Technical details/);
  assert.doesNotMatch(failed, /The app handles this|Retries automatically|media-retry-stopped/);
  const pending = renderToStaticMarkup(createElement(DownloadFailureStatus, {
    job: { ...job, status: "queued", error: "[media-retry:1794400000000:1:2] network timeout" },
  }));
  assert.match(pending, /Automatic retry 1 of 2 scheduled.*Eligible after/);
  assert.match(pending, /Connection problem/);
});
test("unknown transfer does not turn the engine's reserved progress into byte progress",()=>{
  assert.equal(transferPercent(null),null);
  assert.match(activityStage(row),/unavailable/);
  assert.equal(activityStage({...row,job:{...row.job,status:"queued"}}),"Waiting to start");
});
test("provider bytes define progress and postprocessing cannot look completed",()=>{
  const live={updated_at_ms:1,phase:"downloading",title:"Actual video",downloaded_bytes:25,total_bytes:100,speed:10,eta:8,lines:[]};
  assert.equal(transferPercent(live),25);
  assert.equal(transferPercent({...live,total_bytes:null}),null);
  assert.equal(transferPercent({...live,phase:"processing"}),null);
  assert.equal(activityTitle({...row,live}),"Actual video");
  assert.equal(activityStage({...row,live:{...live,phase:"processing"}}),"Preparing the saved media");
});
test("metadata fallbacks stay useful without exposing authenticated URL details",()=>{
  const job={...row.job,params_json:JSON.stringify({url:"https://user:secret@example.com/media?id=123&token=private"})};
  assert.equal(activityTitle({...row,job}),"example.com/media");
  for(const status of ["failed","queued","canceled","succeeded"]){
    assert.equal(activityTitle({...row,job:{...job,status,target_title:"Saved title"}}),"Saved title");
  }
});
