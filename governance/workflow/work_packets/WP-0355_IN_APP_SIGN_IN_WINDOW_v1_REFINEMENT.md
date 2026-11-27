---
file_id: wp-0355-in-app-sign-in-window
file_kind: refinement
updated_at: 2026-11-27
---

<topic id="operator-request" wp="WP-0355" updated_at="2026-11-27">

Operator, 2026-11-27, after a Chrome session export failed to import: "can we not do this in app? like the app stores my credentials? or a webviewer that makes me log into youtube or something? how do other apps do this?", then "do the same research for instagram and tiktok", then "Yes, build it" to a sign-in window inside the app.

</topic>

<topic id="scope" wp="WP-0355" updated_at="2026-11-27">

Options gets a "Sign in inside VoxVulgi" strip for YouTube, Instagram and TikTok. It opens a second window on the service's own sign-in page. The operator signs in there. "Save sign-in and test" reads that window's cookies for the service, saves them as the service's saved session through the existing save paths, closes the window and runs the existing sign-in test (YouTube and Instagram; TikTok has none).

Not in scope: storing or typing a password; automating any sign-in step; removing the cookie-file import, the Chrome connector or the browser-session options, which stay as fallbacks; an app-wide access list for app commands.

Superseded 2026-11-27 (topic `sign-in-window-only`): the fallbacks were removed; the sign-in window is the only sign-in.

Spec anchors: `governance/spec/TECHNICAL_DESIGN.md` (YouTube auth, cookie normalization lines near "Browser-export JSON cookie blobs"), `governance/spec/PRODUCT_SPEC.md` (sign-in), `build_rules.md` (no new cards, agent-operable controls).

</topic>

<topic id="research" wp="WP-0355" updated_at="2026-11-27">

Full sources: `governance/research/2026-11-27_in_app_sign_in_research.md`.

- yt-dlp, gallery-dl and the other tools accept cookies only for the three services; no password or OAuth path exists.
- Seal and YTDLnis (Android) and 4K Video Downloader (desktop) sign in through an embedded web view and read its cookie store. No desktop app with a WebView2 sign-in was found.
- Google states that sign-in from embedded frameworks is blocked; enforcement is case by case. Whether it allows WebView2 today is unverified and needs the operator's live test.
- yt-dlp's export guide: sign in in a private window, read the cookies from `youtube.com/robots.txt`, close the window, because open YouTube tabs rotate the account cookies.
- Tauri 2.10.2 (`product/desktop/src-tauri/Cargo.lock`): `WebviewWindowBuilder::data_directory`, `incognito`, `on_navigation`, and `cookies_for_url`, which returns HttpOnly cookies and must not be called from a synchronous command on Windows.
- Tauri source `tauri-2.10.2/src/webview/mod.rs` `on_message`: the access list is checked for plugin commands only unless the app declares an app manifest. This app declares none (`src-tauri/build.rs`), so app commands answer any window.
- cookie crate 0.18.1 `Cookie::domain()` strips the leading dot, so host-only and domain cookies cannot be told apart.

Selected: a Tauri `WebviewWindow` labelled `sign-in-<service>`, InPrivate, own data folder under the profile, https-only navigation; explicit "Save" by the operator; conversion to Netscape cookie text in the engine; a gate that lets only the `main` window call app commands.

Rejected: storing the password (no tool accepts it; Google blocks automated entry); a persistent sign-in profile (keeps a second copy of the session on disk and an open profile rotates YouTube cookies); auto-saving when a login cookie appears (can capture mid-2FA); a full app command access list (about 300 commands, separate work).

</topic>

<topic id="design" wp="WP-0355" updated_at="2026-11-27">

- Engine `product/engine/src/jobs/sign_in_window.rs`: `SignInProvider` (sign-in URL, cookie URL, settle URL, own domains, signed-in cookie names), `SignInWindowCookie`, `sign_in_window_session` → Netscape text of the service's own unexpired cookies, refused when not signed in.
- Shell `product/desktop/src-tauri/src/surreal_desktop_sign_in_window.rs`: commands `sign_in_window_open`, `sign_in_window_save`, `sign_in_window_close`. Save reads cookies on a worker thread, for YouTube first rests on `robots.txt`, then calls `save_normalized_youtube_auth_locked`, `desktop_replace_installed_instagram_auth` / `desktop_replace_instagram_auth`, or `desktop_replace_tiktok_auth`, then destroys the window and removes its data folder.
- Shell `surreal_desktop_mode.rs`: `main_window_commands` wraps the command handler; any window other than `main` is refused.
- A hidden launch keeps the sign-in window hidden.
- Frontend `product/desktop/src/pages/OptionsPage.tsx`: `renderSignInWindowControls` in the YouTube and Instagram sign-in sections and the TikTok session fieldset; style `.sign-in-window-row` in `App.css`. (2026-11-27: replaced by `renderSignIn`, one status strip and one action row per service; see `sign-in-window-only`.)
- Trace event `sign_in_window` with provider and action only (2026-11-27: a pop-up adds action `popup_opened`).
- Pop-ups (2026-11-27): `popups` in `surreal_desktop_sign_in_window.rs` builds each `window.open` request as `sign-in-<service>-popup-<n>` with the opener's window features, InPrivate, https or `about:blank` only; `sign_in_window_close` and the save destroy them with the sign-in window.

</topic>

<topic id="red-team" wp="WP-0355" updated_at="2026-11-27">

| Risk | Failure scenario | Control |
|---|---|---|
| Remote page calls app commands | A page in the sign-in window, or one it links to, invokes a backend command | `main_window_commands` refuses every window but `main`; the window label is in no capability, so plugin commands are refused too; navigation is https only |
| Guest session saved as an account | Operator presses Save before finishing sign-in | `sign_in_window_session` requires the service's login cookies and refuses otherwise; the window stays open |
| Session leaks | Cookies in a log, trace, error or the page | Cookie text is passed only engine-side; errors and traces name no cookie; unit test asserts the refusal text holds no value |
| Session left on disk | A second copy stays in a browser profile | InPrivate window; data folder removed on close and before each open |
| YouTube cookie rotation | The saved session is invalidated by the still-open window | Rest on `robots.txt` before reading; window destroyed right after saving |
| Google refuses the embedded sign-in | Operator cannot sign in to YouTube here | (Superseded 2026-11-27, see `red-team-sign-in-window-only`: the fallbacks were removed.) YouTube's own Google sign-in worked in the window on the operator's PC on 2026-11-27 |
| Wrong site's cookies saved | Google or Facebook cookies end up in the session | Only the service's own domains are kept; TikTok import rejects foreign domains |
| Stale credential overwrite | Another change happened since Options loaded | YouTube and Instagram saves carry the expected generation and fingerprint as today |
| Foreground window during agent work | An agent opens the window in the operator's session | Hidden launches keep the window hidden; agents use hidden launches for proof |
| Deadlock | Cookie read on the window thread | Async commands; cookie reads on a worker thread |
| Sign-in lost on close | Operator signs in, then closes the sign-in window with its own close button (seen on the operator's PC, 2026-11-27 17:27); the private session is discarded | The close is intercepted: a signed-in window is saved first, then closed; Options is told the outcome by event and runs the test |

Minimum controls are the engine unit tests, the shell compile and source-structure tests, and the hidden app-boundary run in the contract's acceptance list.

</topic>

<topic id="validation" wp="WP-0355" updated_at="2026-11-27">

- Engine: `cargo test --lib sign_in_window`.
- Desktop: `npx tsc --noEmit`; contract tests that read `OptionsPage.tsx`, `surreal_desktop_mode.rs` and `App.css`; `cargo test --lib surreal_desktop_mode` in `src-tauri`.
- App boundary, hidden installed-profile proof: open the window for each service through the Options controls, save while signed out (refused, window stays), close; confirm the trace rows and that the main window still works.
- Operator, visible app: sign in to each service in the window and save; the app's sign-in test passes. This is the only proof of a real sign-in.

</topic>

<topic id="sign-in-window-only" wp="WP-0355" status="in_progress" updated_at="2026-11-27" summary="The sign-in window becomes the only sign-in for YouTube, Instagram and TikTok">

Operator, 2026-11-27: "unless pasting cookies still work, lets remove all the other ways to log in.", then "only log in through the pop up from now on". "The pop up" is the in-app sign-in window. Contract decision `D-2026-11-27-sign-in-window-only`.

Scope (implemented in code; verification pending, see `validation-sign-in-window-only`):

- The sign-in window (Options → Video Archiver / Instagram Archiver / TikTok Archiver → "Sign in to <service>") is the only sign-in. It saves the service's single saved session: YouTube config `netscape_cookie_json`, Instagram global auth `cookie`, the TikTok saved session file.
- Removed: browser-session sign-in (yt-dlp `--cookies-from-browser`; the YouTube/Instagram browser choice in Options; TikTok `tiktok_browser_cookie_source`; per-batch and per-subscription browser choices on the archiver pages); the "Open YouTube/Instagram in <browser>" launchers; pasted cookies and imported cookie or session files (Options manual cookie import, TikTok "Import TikTok session file", Instagram single-post pasted sign-in); the Chrome YouTube connector; per-subscription sessions for YouTube and Instagram (refused at save); per-job cookies for YouTube, Instagram and TikTok jobs (refused at enqueue). Image Archiver keeps its own request cookie.
- Backend commands removed: `youtube_auth_open_sign_in`, `instagram_auth_open_sign_in`, `config_youtube_auth_set`, `config_instagram_auth_set`, `youtube_chrome_connector_export`, `tiktok_auth_import_cookie_file`. Added: `config_youtube_auth_clear`, `config_instagram_auth_clear` (sign out with the credential generation/fingerprint CAS). Kept: `config_tiktok_auth_clear`, `config_*_auth_get`, `config_youtube_auth_preflight`, `config_instagram_auth_preflight`, `sign_in_window_open/save/close`.
- Old data: a browser, per-subscription session or per-job cookie saved by an earlier version is ignored; an old job or subscription that asked for a browser needs the saved session. Config files are not rewritten on load; old fields are dropped only at the next save of that file.
- Pop-ups (`window.open`, for example "Continue with Google") open as extra windows of the same private session: https and `about:blank` only, closed with the sign-in window, refused app commands. UNVERIFIED: whether Google accepts OAuth in the app's WebView2 windows; YouTube's own Google sign-in did work in the window on the operator's PC. TikTok's "Use QR code" is the in-window alternative.
- Instagram enumerator accepts the window's Netscape cookie text (it accepted only a single-line Cookie header, so a window session failed with "Instagram login required"); 2 Python tests added.
- Options: one sign-in section per service (status strip, one action row, collapsed technical detail and test link); a "TikTok sign-in" section and a collapsed "Provider API (advanced)"; Instagram "Sign in again" only for "login required" or "checkpoint", otherwise "Test did not finish". The archiver pages lose their sign-in inputs and the "Custom sign-in"/"Options sign-in" badge.

Spec anchors: `governance/spec/PRODUCT_SPEC.md` VV-0355-POLICY-001 to VV-0355-POLICY-007; `governance/spec/TECHNICAL_DESIGN.md` VV-0355-TD-008 to VV-0355-TD-026. Superseded or retired: VV-0339-POLICY-001, VV-0339-POLICY-002, VV-0339-TD-001, VV-0339-TD-002, VV-0355-TD-003 (second sentence), VV-0355-TD-007, and the unnumbered browser, Firefox, cookie-import and per-subscription session statements in both specs.

Not in scope: deleting saved files or old subscription session files; a second account per service; automating any sign-in step.

Research basis: `governance/research/2026-11-27_in_app_sign_in_research.md` (topic `research`). This change removes paths and adds no new sign-in approach; the open risk is Google's embedded sign-in policy for WebView2.

</topic>

<topic id="red-team-sign-in-window-only" wp="WP-0355" status="in_progress" updated_at="2026-11-27">

| Risk | Failure scenario | Control |
|---|---|---|
| Old browser setup silently signed out | An operator who used the Firefox browser session updates; VoxVulgi no longer reads Firefox, so work that needs a sign-in stops | Options shows "Not signed in"; old jobs and subscriptions that asked for a browser count as needing the saved session and wait with "Sign in to <service> in Options" (VV-0355-TD-017); nothing is deleted |
| Google refuses OAuth in the app window | "Continue with Google" fails in the sign-in pop-up | Pop-ups share the private session (VV-0355-TD-019); TikTok "Use QR code" is the in-window alternative; recorded as UNVERIFIED until the operator's test (VV-0355-TD-020) |
| Pop-up flow targets the wrong window | A site's pop-up reports its result to a window outside the sign-in session, or outlives the sign-in | Pop-ups open in the same private session as their sign-in window, load https or `about:blank` only, are refused app commands and are destroyed with the sign-in window (VV-0355-TD-019) |
| Access lost for a second account | A profile visible only to a second account used a per-subscription session, which is no longer read | Operator decision: one account per service. The old session file is kept, not read, and can be cleared (VV-0355-TD-013) |
| Old settings lost | Removing fields drops a stored browser choice or subscription session on load | Load does not rewrite files; old fields are dropped only at the next save of that file (VV-0355-TD-018); subscription session files are not deleted automatically |
| Removed command still called | An older frontend or agent script calls `config_youtube_auth_set` or `tiktok_auth_import_cookie_file` | The commands are gone from the handler and the call fails; `youtubeSignInRecoveryContract.test.ts` asserts their absence; `/agent/capabilities` and the manual list `youtube.auth.import_session` and `tools.chrome_connector_export` as not served |
| Window session refused by the Instagram enumerator | The enumerator accepted only a Cookie header and reported "Instagram login required" for a window session | It parses Netscape text, keeps instagram.com cookies and requires `sessionid`; 2 Python tests (VV-0355-TD-021) |
| False "Sign in again" for Instagram | A missing tool, network error or rate limit makes the operator sign in again needlessly | "Sign in again" only for "login required" or "checkpoint"; other failures show "Test did not finish" (VV-0355-TD-025) |
| Stale sign-out | Sign out removes a session saved after Options loaded | YouTube and Instagram sign-out carry the expected generation and fingerprint (VV-0355-TD-016). `config_tiktok_auth_clear` has no CAS; Options offers Sign out only while no sign-in window is open |

Minimum controls are the acceptance items of decision `D-2026-11-27-sign-in-window-only` in the contract and the checks in `validation-sign-in-window-only`.

</topic>

<topic id="validation-sign-in-window-only" wp="WP-0355" status="in_progress" updated_at="2026-11-27">

- Frontend: the contract tests that read `OptionsPage.tsx`, `LibraryPage.tsx`, `surreal_desktop_mode.rs` and `agentManual.json` (`node --import tsx --test tests/<file>.test.ts` from `product/desktop`); `npx tsc --noEmit`.
- Engine: the focused Rust tests for config loading, subscription save refusal and per-job cookie refusal; the enumerator's Python tests in `test_instagram_trial_auth.py`.
- App boundary, hidden launch: snapshots and `/agent/ui_audit` of the YouTube, Instagram and TikTok sign-in sections and of the archiver pages; a sign-in pop-up opens and closes with its sign-in window.
- Operator, installed app: sign in to each service in the window, test, sign out; an old job or subscription that asked for a browser waits for the saved session.

</topic>
