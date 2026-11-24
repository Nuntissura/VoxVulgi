import { invoke as invokeTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const get = id => document.getElementById(id);
const status = message => { get("status").textContent = message; };
const invoke = (command, input = {}) => invokeTauri("surreal_trial_command", {command, input});
let offset = 0;

function showRows(element, rows, label) {
  element.replaceChildren(...rows.map(row => {
    const item = document.createElement("li");
    item.textContent = label(row);
    return item;
  }));
}

async function busy(button, work) {
  button.disabled = true;
  status("Working...");
  try {
    await work();
  } catch (error) {
    status(String(error));
  } finally {
    button.disabled = false;
  }
}

get("enqueue").onclick = () => busy(get("enqueue"), async () => {
  const urls = get("urls").value.split(/\r?\n/).map(url => url.trim()).filter(Boolean);
  const result = await invoke("queue.enqueue", {urls});
  showRows(get("queue-results"), result.results, row => row.status + " · " + row.url);
  status(result.queued + " queued from " + result.requested + " links.");
});

async function loadPlaylist() {
  const id = get("playlist").value;
  if (!id) return;
  const page = await invoke("playlists.items", {id, limit: 50, offset});
  showRows(get("items"), page.items, row => row.title || row.id);
  status(page.total + " items · page " + (Math.floor(offset / 50) + 1));
  get("more-items").disabled = offset + page.items.length >= page.total;
}

async function loadPlaylists() {
  const playlists = await invoke("playlists.list");
  get("playlist").replaceChildren(...playlists.map(row => new Option(row.title || row.id, row.id)));
  offset = 0;
  await loadPlaylist();
}

async function priority() {
  const result = await invoke("queue.priority");
  const rows = Array.isArray(result) ? result : result.eligible;
  showRows(get("priority"), rows, row => (row.target_title || row.job_id || row.id) + " · attempt " + row.attempt_no);
  status(rows.length + " priority jobs.");
}

function workerLabel(row) {
  const name = row.title || row.target_title || row.id || row.vv_id;
  const reason = row.error || "";
  const scheduled = /^\[media-retry:(\d+):([12]):2\] (.+)$/.exec(reason);
  if (scheduled) {
    const time = new Date(Number(scheduled[1])).toLocaleTimeString();
    return name + " | Retry " + scheduled[2] + " of 2 at " + time + " | " + scheduled[3];
  }
  const partial = /^\[media-image-partial:(\d+):(\d+)\] (.+)$/.exec(reason);
  if (partial) {
    return name + " | Completed with image failures | " + partial[2] + " saved, " + partial[1] + " failed | " + partial[3];
  }
  const exhausted = /^\[media-retry-stopped:exhausted\] (.+)$/.exec(reason);
  const text = exhausted ? "Retry limit reached | " + exhausted[1] : reason;
  const details = row.discovered == null ? "" : " | " + row.discovered + " found, " + (row.held || 0) + " held";
  const due = row.provider_retry_at ? " | Next eligible " + new Date(row.provider_retry_at).toLocaleString() : "";
  return name + " | " + row.status + " | attempt " + row.attempt_no + details + due + (text ? " | " + text : "");
}

async function loadWorkers() {
  const result = await invoke("workers.status");
  get("worker-mode").textContent = result.enabled
    ? (result.paused ? "Trial workers paused." : "Only jobs enrolled in this copy can run.")
    : "This trial was started with download workers disabled.";
  get("run-videos").disabled = !result.fixture_enabled;
  get("run-images").disabled = !result.fixture_enabled;
  get("provider-inputs").hidden = !result.provider_enabled;
  showRows(get("worker-results"), result.jobs, workerLabel);
  if (get("status").textContent === "Working...") status("");
}

const pages = ["singles", "playlists", "jobs", "workers"];
for (const page of pages) {
  get("tab-" + page).onclick = () => {
    for (const tab of pages) {
      get(tab).hidden = tab !== page;
      get("tab-" + tab).setAttribute("aria-selected", String(tab === page));
    }
    status("");
    if (page === "playlists") busy(get("tab-playlists"), loadPlaylists);
    if (page === "jobs") busy(get("tab-jobs"), priority);
    if (page === "workers") busy(get("tab-workers"), loadWorkers);
  };
}

get("playlist").onchange = () => {
  offset = 0;
  loadPlaylist().catch(error => status(String(error)));
};
get("more-items").onclick = () => {
  offset += 50;
  loadPlaylist().catch(error => status(String(error)));
};
get("refresh").onclick = () => busy(get("refresh"), priority);

for (const [button, command] of [["run-videos", "workers.enqueue_video"], ["run-images", "workers.enqueue_images"]]) {
  get(button).onclick = () => busy(get(button), async () => {
    const urls = get("worker-urls").value.split(/\r?\n/).map(url => url.trim()).filter(Boolean);
    await invoke(command, {urls});
    await loadWorkers();
    status("Submitted to the trial workers.");
  });
}
for (const [button, command] of [["run-provider", "workers.enqueue_provider"], ["refresh-provider", "workers.refresh_provider"]]) {
  get(button).onclick = () => busy(get(button), async () => {
    const result = await invoke(command, {provider: get("worker-provider").value, url: get("provider-url").value.trim()});
    await loadWorkers();
    status((result.status || result.results?.[0]?.status || "submitted").replaceAll("_", " "));
  });
}
get("refresh-workers").onclick = () => busy(get("refresh-workers"), loadWorkers);
let refreshingWorkers = false;
setInterval(async () => {
  if (get("workers").hidden || refreshingWorkers) return;
  refreshingWorkers = true;
  try {
    await loadWorkers();
  } catch (error) {
    status(String(error));
  } finally {
    refreshingWorkers = false;
  }
}, 1500);

listen("surreal-trial-view", ({payload}) => {
  get("tab-" + payload)?.click();
}).catch(error => status(String(error)));
