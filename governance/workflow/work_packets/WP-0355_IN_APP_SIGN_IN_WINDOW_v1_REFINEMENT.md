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
- Frontend `product/desktop/src/pages/OptionsPage.tsx`: `renderSignInWindowControls` in the YouTube and Instagram sign-in sections and the TikTok session fieldset; style `.sign-in-window-row` in `App.css`.
- Trace event `sign_in_window` with provider and action only.

</topic>

<topic id="red-team" wp="WP-0355" updated_at="2026-11-27">

| Risk | Failure scenario | Control |
|---|---|---|
| Remote page calls app commands | A page in the sign-in window, or one it links to, invokes a backend command | `main_window_commands` refuses every window but `main`; the window label is in no capability, so plugin commands are refused too; navigation is https only |
| Guest session saved as an account | Operator presses Save before finishing sign-in | `sign_in_window_session` requires the service's login cookies and refuses otherwise; the window stays open |
| Session leaks | Cookies in a log, trace, error or the page | Cookie text is passed only engine-side; errors and traces name no cookie; unit test asserts the refusal text holds no value |
| Session left on disk | A second copy stays in a browser profile | InPrivate window; data folder removed on close and before each open |
| YouTube cookie rotation | The saved session is invalidated by the still-open window | Rest on `robots.txt` before reading; window destroyed right after saving |
| Google refuses the embedded sign-in | Operator cannot sign in to YouTube here | File import, Chrome connector and browser session remain; result recorded after the operator's live test |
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
