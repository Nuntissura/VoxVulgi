import { youtubeCookieExport } from "./cookies.js";

const button = document.getElementById("export");
const status = document.getElementById("status");
button.addEventListener("click", async () => {
  button.disabled = true;
  status.textContent = "Reading this profile's YouTube session…";
  let url;
  try {
    const cookies = await chrome.cookies.getAll({ domain: "youtube.com" });
    const json = youtubeCookieExport(cookies);
    url = URL.createObjectURL(new Blob([json], { type: "application/json" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = `voxvulgi_youtube_session_${new Date().toISOString().replace(/[:.]/g, "-")}.json`;
    link.click();
    status.textContent = "Export requested. Choose the downloaded JSON file in VoxVulgi, then Save and test. YouTube has not been verified yet.";
  } catch {
    // Browser errors can contain cookie data; expose only a fixed recovery message.
    status.textContent = "Could not export a signed-in YouTube session. Confirm YouTube plays while signed in to this Chrome profile and retry.";
  } finally {
    if (url) setTimeout(() => URL.revokeObjectURL(url), 1000);
    button.disabled = false;
  }
});
