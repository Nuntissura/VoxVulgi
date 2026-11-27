//! In-app sign-in window (WP-0355). A second WebView2 window, private (InPrivate) and with its own
//! data folder, shows the real site's sign-in page; the operator signs in there. Saving reads that
//! window's cookies for the site and stores them through the same paths as an imported session,
//! then closes the window so the session is never used from it again. The page in this window gets
//! no app commands: its label is in no capability. No cookie is logged, traced or returned.

use std::{
    sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use tauri::{
    webview::{NewWindowFeatures, NewWindowResponse},
    Emitter, Manager, State,
};
use voxvulgi_engine::{
    config, jobs,
    jobs::sign_in_window::{sign_in_window_session, SignInProvider, SignInWindowCookie},
    paths::AppPaths, surreal_trial::SurrealTrial,
};

use super::{auth_error, Startup};

const SETTLE_TIMEOUT: Duration = Duration::from_secs(20);

fn provider(value: &str) -> Result<SignInProvider, String> {
    SignInProvider::parse(value).ok_or_else(|| "Unknown sign-in service".to_string())
}

fn label(provider: SignInProvider) -> String {
    format!("sign-in-{}", provider.id())
}

fn data_directory(paths: &AppPaths, provider: SignInProvider) -> std::path::PathBuf {
    paths.base_dir.join("webview_sign_in").join(provider.id())
}

fn popup_prefix(provider: SignInProvider) -> String {
    format!("{}-popup-", label(provider))
}

/// Only web pages over https load in a sign-in window; a new pop-up starts on about:blank.
fn allowed_page(url: &tauri::Url) -> bool {
    url.scheme() == "https" || url.as_str() == "about:blank"
}

type PopupHandler = Box<dyn Fn(tauri::Url, NewWindowFeatures) -> NewWindowResponse<tauri::Wry> + Send + Sync>;

/// Sign-in pages open pop-ups of their own, such as "Continue with Google". Each one opens as a
/// window of the same private session, so a sign-in finished there reaches the sign-in window.
fn popups(app: tauri::AppHandle, provider: SignInProvider, hidden: bool) -> PopupHandler {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Box::new(move |url, features| {
        if !allowed_page(&url) {
            return NewWindowResponse::Deny;
        }
        let label = format!("{}{}", popup_prefix(provider), NEXT.fetch_add(1, Ordering::Relaxed));
        let Ok(blank) = "about:blank".parse() else { return NewWindowResponse::Deny; };
        let built = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::External(blank))
            .window_features(features)
            .title(format!("Sign in to {} - VoxVulgi", provider.label()))
            .incognito(true)
            .visible(!hidden)
            .focused(!hidden)
            .on_navigation(allowed_page)
            .on_new_window(popups(app.clone(), provider, hidden))
            .build();
        match built {
            Ok(window) => {
                if hidden {
                    let _ = crate::hide_agent_headless_window(&window);
                }
                if let Some(paths) = app.try_state::<AppPaths>() {
                    trace(&paths, provider, "popup_opened", "info");
                }
                NewWindowResponse::Create { window }
            }
            Err(_) => NewWindowResponse::Deny,
        }
    })
}

/// The engine's own sentence for a refused session, without the generic error prefix.
fn plain(error: voxvulgi_engine::EngineError) -> String {
    match error {
        voxvulgi_engine::EngineError::InstallFailed(message) => jobs::redact_auth_credential_locators(&message),
        other => auth_error(other),
    }
}

/// Removes the window's data folder once its browser process lets go of it.
fn remove_data_directory(directory: std::path::PathBuf) {
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while std::fs::remove_dir_all(&directory).is_err() && directory.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

fn trace(paths: &AppPaths, provider: SignInProvider, action: &str, level: &str) {
    let _ = crate::append_diagnostics_trace_row_best_effort(
        paths, "sign_in_window", json!({"provider": provider.id(), "action": action}), level,
    );
}

/// Opens the sign-in window for one service, or brings the open one forward. A hidden launch keeps
/// it hidden.
#[tauri::command]
pub(super) async fn sign_in_window_open(
    app: tauri::AppHandle, paths: State<'_, AppPaths>, startup: State<'_, Startup>, provider: String,
) -> Result<Value, String> {
    let provider = self::provider(&provider)?;
    let hidden = startup.hidden();
    let label = label(provider);
    if let Some(window) = app.get_webview_window(&label) {
        if !hidden {
            window.show().map_err(|error| error.to_string())?;
            window.set_focus().map_err(|error| error.to_string())?;
        }
        return Ok(json!({"open": true, "reused": true}));
    }
    let data = data_directory(&paths, provider);
    // Nothing of an earlier sign-in is reused; a leftover folder is only cache.
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).map_err(|_| "Could not prepare the sign-in window folder")?;
    let url = provider.sign_in_url().parse().map_err(|_| "Invalid sign-in address")?;
    let window = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::External(url))
        .title(format!("Sign in to {} - VoxVulgi", provider.label()))
        .inner_size(540.0, 780.0)
        .data_directory(data)
        .incognito(true)
        .visible(false)
        .focused(false)
        .on_navigation(|url| url.scheme() == "https")
        .on_new_window(popups(app.clone(), provider, hidden))
        .build()
        .map_err(|error| format!("Could not open the sign-in window: {error}"))?;
    // Closing the window itself after signing in is the natural end: save then, not discard.
    let handler_app = app.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let app = handler_app.clone();
            std::thread::spawn(move || finish_on_close(app, provider));
        }
    });
    if hidden {
        crate::hide_agent_headless_window(&window)?;
    } else {
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
    }
    trace(&paths, provider, "opened", "info");
    Ok(json!({"open": true, "reused": false}))
}

/// Closes the sign-in window without saving anything.
#[tauri::command]
pub(super) async fn sign_in_window_close(
    app: tauri::AppHandle, paths: State<'_, AppPaths>, provider: String,
) -> Result<Value, String> {
    let provider = self::provider(&provider)?;
    let was_open = close(&app, &paths, provider);
    if was_open {
        trace(&paths, provider, "closed_unsaved", "info");
    }
    Ok(json!({"open": false, "was_open": was_open}))
}

/// Saves the signed-in session of the sign-in window as the service's saved session and closes the
/// window. A window that is not signed in is refused and stays open on its page.
#[tauri::command]
pub(super) async fn sign_in_window_save(
    app: tauri::AppHandle, store: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    provider: String, expected_credential_generation: Option<u64>,
    expected_credential_fingerprint: Option<String>,
) -> Result<Value, String> {
    let provider = self::provider(&provider)?;
    let window = app.get_webview_window(&label(provider))
        .ok_or("The sign-in window is not open. Open it and sign in first.")?;
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    let worker_paths = paths.clone();
    // Cookie reads block on the window's own thread, so they run on a worker thread.
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let session = read_session(provider, &window)?;
        save_session(
            provider, &store, &worker_paths, session,
            expected_credential_generation, expected_credential_fingerprint,
        )
    }).await.map_err(|_| "Sign-in save worker failed".to_string())?;
    match saved {
        Ok(status) => {
            close(&app, &paths, provider);
            trace(&paths, provider, "saved", "info");
            Ok(status)
        }
        Err(error) => {
            trace(&paths, provider, "save_refused", "warn");
            Err(error)
        }
    }
}

/// The operator closed the sign-in window. A signed-in window is saved as if Save had been chosen,
/// against the saved session as it is now; otherwise it closes without saving. Options learns the
/// outcome through the `sign-in-window-closed` event (service, outcome and message; never a cookie).
fn finish_on_close(app: tauri::AppHandle, provider: SignInProvider) {
    static FINISHING: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    {
        let Ok(mut finishing) = FINISHING.lock() else { return; };
        if finishing.contains(&provider.id()) { return; }
        finishing.push(provider.id());
    }
    let paths = app.state::<AppPaths>().inner().clone();
    let (outcome, message) = match app.get_webview_window(&label(provider)) {
        None => ("closed_unsaved", None),
        Some(window) => {
            let signed_in = window_cookies(provider, &window)
                .is_ok_and(|cookies| sign_in_window_session(provider, cookies).is_ok());
            if !signed_in {
                ("closed_unsaved", None)
            } else {
                let store = Arc::clone(app.state::<Arc<SurrealTrial>>().inner());
                let saved = read_session(provider, &window).and_then(|session| {
                    let (generation, fingerprint) = current_revision(provider, &store, &paths)?;
                    save_session(provider, &store, &paths, session, generation, fingerprint)
                });
                match saved {
                    Ok(_) => ("saved", None),
                    Err(error) => ("save_failed", Some(error)),
                }
            }
        }
    };
    close(&app, &paths, provider);
    let action = match outcome { "saved" => "saved_on_close", "save_failed" => "save_failed_on_close", _ => "closed_by_operator" };
    trace(&paths, provider, action, if outcome == "save_failed" { "warn" } else { "info" });
    let _ = app.emit_to("main", "sign-in-window-closed", json!({
        "provider": provider.id(), "outcome": outcome, "message": message,
    }));
    if let Ok(mut finishing) = FINISHING.lock() {
        finishing.retain(|id| *id != provider.id());
    }
}

fn current_revision(
    provider: SignInProvider, store: &SurrealTrial, paths: &AppPaths,
) -> Result<(Option<u64>, Option<String>), String> {
    match provider {
        SignInProvider::Youtube => config::youtube_auth_revision(paths)
            .map(|revision| (Some(revision.credential_generation), Some(revision.credential_fingerprint)))
            .map_err(plain),
        SignInProvider::Instagram => store.desktop_instagram_auth_revision(paths)
            .map(|revision| (Some(revision.credential_generation), Some(revision.credential_fingerprint)))
            .map_err(plain),
        SignInProvider::Tiktok => Ok((None, None)),
    }
}

fn close(app: &tauri::AppHandle, paths: &AppPaths, provider: SignInProvider) -> bool {
    let prefix = popup_prefix(provider);
    for (popup_label, popup) in app.webview_windows() {
        if popup_label.starts_with(&prefix) {
            let _ = popup.destroy();
        }
    }
    let Some(window) = app.get_webview_window(&label(provider)) else { return false; };
    let _ = window.destroy();
    // The browser process holds the folder for a moment after the window is gone.
    remove_data_directory(data_directory(paths, provider));
    true
}

fn window_cookies(provider: SignInProvider, window: &tauri::WebviewWindow) -> Result<Vec<SignInWindowCookie>, String> {
    let url = provider.cookie_url().parse().map_err(|_| "Invalid session address")?;
    let cookies = window.cookies_for_url(url).map_err(|_| "Could not read the sign-in window's session")?;
    Ok(cookies.into_iter().map(|cookie| SignInWindowCookie {
        domain: cookie.domain().unwrap_or_default().to_string(),
        path: cookie.path().unwrap_or("/").to_string(),
        name: cookie.name().to_string(),
        value: cookie.value().to_string(),
        secure: cookie.secure().unwrap_or(false),
        http_only: cookie.http_only().unwrap_or(false),
        expires_unix: cookie.expires_datetime().map(|at| at.unix_timestamp()).unwrap_or(0),
    }).collect())
}

fn read_session(provider: SignInProvider, window: &tauri::WebviewWindow) -> Result<String, String> {
    // A guest window is refused before it leaves the page the operator is on.
    sign_in_window_session(provider, window_cookies(provider, window)?).map_err(plain)?;
    if let Some(settle) = provider.settle_url() {
        let target: tauri::Url = settle.parse().map_err(|_| "Invalid session address")?;
        window.navigate(target.clone()).map_err(|_| "Could not finish the sign-in window's session")?;
        let deadline = Instant::now() + SETTLE_TIMEOUT;
        while window.url().map_or(true, |url| url.path() != target.path() || url.host_str() != target.host_str()) {
            if Instant::now() >= deadline {
                return Err("The sign-in window did not finish loading. Try saving again.".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        std::thread::sleep(Duration::from_millis(800));
    }
    sign_in_window_session(provider, window_cookies(provider, window)?).map_err(plain)
}

fn save_session(
    provider: SignInProvider, store: &SurrealTrial, paths: &AppPaths, session: String,
    expected_generation: Option<u64>, expected_fingerprint: Option<String>,
) -> Result<Value, String> {
    let value = match provider {
        SignInProvider::Youtube => {
            let _guard = crate::YOUTUBE_AUTH_OPERATION_LOCK
                .get_or_init(|| Mutex::new(()))
                .lock().map_err(|_| "YouTube auth operation lock is poisoned")?;
            let config_value = config::YoutubeAuthConfig {
                netscape_cookie_json: jobs::normalize_copied_youtube_auth_cookie(paths, Some(session))
                    .map_err(plain)?,
                last_verified_at_ms: None,
                reconnect_required_at_ms: None,
            };
            serde_json::to_value(crate::save_normalized_youtube_auth_locked(
                paths, config_value, expected_generation, expected_fingerprint,
            )?)
        }
        SignInProvider::Instagram => {
            let revision = store.desktop_replace_instagram_auth(
                paths, Some(session), expected_generation, expected_fingerprint.as_deref(),
            ).map_err(plain)?;
            serde_json::to_value(crate::InstagramAuthConfigStatus {
                configured: revision.configured,
                manual_cookie_configured: revision.manual_cookie_configured,
                credential_generation: revision.credential_generation,
                credential_fingerprint: revision.credential_fingerprint,
                cleanup_warning: revision.cleanup_warning,
            })
        }
        SignInProvider::Tiktok => serde_json::to_value(
            store.desktop_replace_tiktok_auth(paths, Some(session)).map_err(plain)?,
        ),
    };
    value.map_err(|_| "Could not report the saved session".to_string())
}

#[cfg(test)]
mod tests {
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

    #[tauri::command]
    fn gate_probe() -> &'static str {
        "answered"
    }

    fn call(app: &tauri::App<tauri::test::MockRuntime>, label: &str, url: &str) -> Result<String, serde_json::Value> {
        let window = tauri::WebviewWindowBuilder::new(app, label, Default::default()).build().unwrap();
        get_ipc_response(&window, tauri::webview::InvokeRequest {
            cmd: "gate_probe".into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: url.parse().unwrap(),
            body: tauri::ipc::InvokeBody::default(),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        }).map(|body| body.deserialize::<String>().unwrap())
    }

    #[test]
    fn only_the_main_window_reaches_app_commands() {
        // Tauri alone answers an app command from any window, even on a remote page.
        let open = mock_builder().invoke_handler(tauri::generate_handler![gate_probe])
            .build(mock_context(noop_assets())).unwrap();
        assert_eq!(call(&open, "sign-in-youtube", "https://www.youtube.com/").unwrap(), "answered");

        let gated = mock_builder()
            .invoke_handler(super::super::main_window_commands(tauri::generate_handler![gate_probe]))
            .build(mock_context(noop_assets())).unwrap();
        assert_eq!(call(&gated, "main", "http://tauri.localhost").unwrap(), "answered");
        for (label, url) in [
            ("sign-in-youtube", "https://www.youtube.com/"),
            ("sign-in-instagram", "https://www.instagram.com/"),
            ("sign-in-tiktok", "http://tauri.localhost"),
        ] {
            assert_eq!(call(&gated, label, url).unwrap_err(), serde_json::json!("This window cannot use VoxVulgi commands"));
        }
    }
}
