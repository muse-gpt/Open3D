//! Desktop host binding for the Open3D workbench.
//!
//! The window slot, static content mapping, message queue and event pump live
//! in the WAE desktop host (`wae::desktop`); this addon only projects typed
//! Open3D opening options onto it. It is a separate module from `open3d-napi`
//! so the headless SDK, the browser module and the native export tree never
//! load a window host, and the product N-API export keeps its two direct
//! dependencies.

#![deny(missing_docs)]

use wae::desktop::{self, WindowOptions};
use wae::{Bytes, Error, Result, function, object, register_module};

/// Opening options sent by the main package when it launches Viewer or Editor.
#[object(deny_unknown_fields)]
struct WindowOpenRequest {
    /// Static content directory holding `index.html`.
    content_dir: String,
    /// Window title.
    title: Option<String>,
    /// Session id the main package will answer under.
    session_id: Option<String>,
    /// Project revision the window opens on, informational for the host.
    #[allow(dead_code)]
    revision: Option<u32>,
}

/// What one opening request answered.
#[object(deny_unknown_fields)]
struct WindowOpenAnswer {
    /// Whether a new window was opened.
    opened: bool,
    /// Why an opening was refused, for example `gui_already_open`.
    reason: Option<String>,
    /// Window title when opened.
    title: Option<String>,
    /// Session id when opened.
    session_id: Option<String>,
}

/// Opens the workbench window; a live window is refused without being replaced.
#[function(js_name = "openWindow")]
fn open_window(request: WindowOpenRequest) -> Result<WindowOpenAnswer> {
    if desktop::is_open() {
        return Ok(WindowOpenAnswer {
            opened: false,
            reason: Some("gui_already_open".to_owned()),
            title: None,
            session_id: None,
        });
    }
    let title = request.title.unwrap_or_else(|| "Open3D Workbench".to_owned());
    let session_id = request.session_id.unwrap_or_else(|| "session-1".to_owned());
    let options = WindowOptions::from_content_dir(request.content_dir, &title).with_size(1440, 900);
    desktop::open(options).map_err(|error| Error::new(format!("gui_open_failed: {error}")).code("gui_open_failed"))?;
    Ok(WindowOpenAnswer { opened: true, reason: None, title: Some(title), session_id: Some(session_id) })
}

/// Pumps one batch of window messages and answers the pending page requests.
///
/// The main package owns the session and answers each request through
/// [`post_window_message`].
#[function(js_name = "pumpWindowEvents")]
fn pump_window_events() -> Result<Vec<String>> {
    let _alive = desktop::pump();
    Ok(desktop::take_messages())
}

/// Posts one reply back to the workbench page; a closed window drops it.
#[function(js_name = "postWindowMessage")]
fn post_window_message(message: String) -> Result<()> {
    desktop::post(&message).map_err(|error| Error::new(format!("gui_post_failed: {error}")).code("gui_post_failed"))
}

/// Posts one binary reply with JSON metadata to the workbench page.
///
/// The metadata rides in the shared buffer event alongside the bytes, so a render
/// frame reaches the page as raw PNG bytes instead of base64 text.
#[function(js_name = "postWindowBinary")]
fn post_window_binary(metadata: String, bytes: Bytes) -> Result<()> {
    desktop::post_binary(&metadata, &bytes.0).map_err(|error| Error::new(format!("gui_post_failed: {error}")).code("gui_post_failed"))
}

/// Closes the workbench window and releases its session.
#[function(js_name = "closeWindow")]
fn close_window() -> Result<()> {
    desktop::close();
    Ok(())
}

/// Whether a workbench window is currently open.
#[function(js_name = "isWindowOpen")]
fn is_window_open() -> Result<bool> {
    Ok(desktop::is_open())
}

register_module![open_window, pump_window_events, post_window_message, post_window_binary, close_window, is_window_open];
