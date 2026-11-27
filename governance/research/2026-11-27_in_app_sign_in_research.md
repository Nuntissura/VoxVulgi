---
file_id: research-2026-11-27-in-app-sign-in
file_kind: research_note
updated_at: 2026-11-27
---

<topic id="question" status="open" updated_at="2026-11-27" summary="Operator question on in-app sign-in for YouTube, Instagram and TikTok">

## Question

Operator, 2026-11-27: can VoxVulgi store the credentials, or show a web view to log into YouTube, Instagram and TikTok? How do other apps do this?

Web research by two agents on 2026-11-27. `UNVERIFIED` marks what no source confirmed. Nothing here is implemented or decided.

</topic>

<topic id="youtube" status="researched" updated_at="2026-11-27" summary="YouTube: cookies only; embedded sign-in works in Android apps, unproven in WebView2">

## YouTube

- yt-dlp accepts cookies only. Password login is unsupported and OAuth was removed on 2024-11-16 ([extractor code](https://github.com/yt-dlp/yt-dlp/blob/master/yt_dlp/extractor/youtube/_base.py), [PR 11558](https://github.com/yt-dlp/yt-dlp/pull/11558)).
- yt-dlp's export advice: sign in inside a private window, open `youtube.com/robots.txt` in that tab, export, then close the window, because "YouTube rotates account cookies frequently on open YouTube browser tabs". It warns of temporary or permanent account bans and suggests a throwaway account ([wiki](https://github.com/yt-dlp/yt-dlp/wiki/Extractors#exporting-youtube-cookies)).
- Chrome 127+ App-Bound Encryption stops `--cookies-from-browser` for Chrome, and the same code path covers Edge and Opera ([Google](https://security.googleblog.com/2024/07/improving-security-of-chrome-cookies-on.html), [yt-dlp issue 10927](https://github.com/yt-dlp/yt-dlp/issues/10927), [Edge policy](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-browser-policies/applicationboundencryptionenabled)). Opera: UNVERIFIED.
- Since May 2026 Chrome on Windows binds Google session cookies to the TPM (Device Bound Session Credentials). Effect on exported cookies: UNVERIFIED ([Google](https://workspaceupdates.googleblog.com/2026/05/prevent-account-takeovers-with-DBSC-now-generally-available-in-the-Chrome-browser-for-Windows.html)).
- Google states that sign-ins from embedded frameworks are blocked ([2020 guidance](https://developers.googleblog.com/2020/08/guidance-for-our-effort-to-block-less-secure-browser-and-apps.html), [help page](https://support.google.com/accounts/answer/7675428)). Enforcement is case by case.
- Apps with an embedded sign-in: 4K Video Downloader (QtWebEngine; Google may refuse, [vendor page](https://www.4kdownload.com/troubleshooting/troubleshooting-cant-login-to-youtube)), Seal and YTDLnis on Android (WebView sign-in, then read the WebView cookie store and write a Netscape file; reported working in 2025 and 2026: [Seal](https://github.com/JunkFood02/Seal/issues/2100), [YTDLnis](https://github.com/deniscerri/ytdlnis/issues/1092)).
- Desktop apps with cookie file or browser cookies only: Open Video Downloader, Parabolic, Media Downloader, Tartube, JDownloader, Pinchflat, Tube Archivist. No desktop app with a WebView2 sign-in was found.
- WebView2 can read HttpOnly cookies ([cookie API](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2cookie)); Tauri 2 `cookies_for_url` returns them and must be called from async code on Windows ([docs](https://docs.rs/tauri/latest/tauri/webview/struct.Webview.html)). Whether Google allows sign-in inside WebView2 today: UNVERIFIED, reports are mixed ([WebView2Feedback 1647](https://github.com/MicrosoftEdge/WebView2Feedback/issues/1647)).

</topic>

<topic id="instagram-tiktok" status="researched" updated_at="2026-11-27" summary="Instagram and TikTok: cookies only in open-source tools; no embedded-view ban found">

## Instagram and TikTok

- yt-dlp and gallery-dl use cookies only for both services; gallery-dl logs that Instagram username and password login is no longer supported ([yt-dlp Instagram](https://raw.githubusercontent.com/yt-dlp/yt-dlp/master/yt_dlp/extractor/instagram.py), [gallery-dl Instagram](https://raw.githubusercontent.com/mikf/gallery-dl/master/gallery_dl/extractor/instagram.py), [yt-dlp TikTok](https://raw.githubusercontent.com/yt-dlp/yt-dlp/master/yt_dlp/extractor/tiktok.py)).
- instaloader calls its password login failure-prone and recommends a kept session or a Firefox import ([troubleshooting](https://instaloader.github.io/troubleshooting.html)). instagrapi offers password plus 2FA on the private mobile API and calls itself fragile ([README](https://github.com/subzeroid/instagrapi)).
- Apps with an in-app sign-in: 4K Stogram, 4K Tokkit, 4K Video Downloader Plus in-app browser, Bulk Image Downloader, YTDLnis. Mechanisms of the 4K apps: UNVERIFIED. Cookie paste or file: JDownloader, Cyberdrop-DL, SCrawler.
- No policy or report was found of Instagram or TikTok blocking a desktop embedded view (UNVERIFIED either way). "Continue with Google" inside an embedded view is expected to fail. TikTok's login captcha is engine-sensitive ([Mozilla bug](https://bugzilla.mozilla.org/show_bug.cgi?id=1924500)).
- Cookies: Instagram `sessionid` (plus `csrftoken`, `ds_user_id`, `mid`, `ig_did`); TikTok `sid_tt` kept 2 months, `ttwid` 1 year ([TikTok cookie policy](https://www.tiktok.com/legal/page/global/cookie-policy/en)). Logging out in the browser ends an exported session ([JDownloader](https://support.jdownloader.org/en/knowledgebase/article/account-cookie-login-instructions)).
- Chrome App-Bound Encryption blocks browser-cookie reading for these sites too; Firefox works.

</topic>

<topic id="options" status="proposal" updated_at="2026-11-27" summary="Options for VoxVulgi, not decided">

## Options for VoxVulgi

1. Sign-in window inside the app (WebView2 with its own data folder): the operator signs in on the real site, the app reads that site's cookies with `cookies_for_url` and saves them as today's session. No password is stored; 2FA and captchas are handled by the operator. Risk: Google may refuse sign-in in the embedded view (needs a live test); a new browser profile can trigger a one-time checkpoint on Instagram and TikTok.
2. Keep the cookie-file import as the fallback for all three services.
3. Reading an installed browser: Firefox only on Windows.

Storing the account password is not viable: none of the download tools accept a password for these services.

</topic>
