// SPDX-License-Identifier: GPL-3.0-or-later
//! Capture backends: X11 direct, xdg-desktop-portal (Wayland), with a
//! logged fallback chain.
//!
//! Phase 0 notes (see docs/phase0-results.md):
//! - ashpd/zbus is built with the `async-io` runtime (not Tokio), so portal
//!   calls run both on the GLib main context (GTK app, focused window
//!   first) and under `capture_blocking`'s throwaway Tokio runtime (CLI).
//! - Sandboxed portal requests need a focused parent window: GNOME
//!   denies the screenshot access dialog to window-less requests.
//! - The portal returns a URI only — no output geometry. Portal frames
//!   therefore carry no `OutputInfo` until the app enriches them via GDK.

mod portal;
mod x11;

use async_trait::async_trait;
use printshot_core::{CaptureRequest, CoreError, Frame};
use thiserror::Error;

pub use ashpd::desktop::file_chooser::SelectedFiles as FileChooser;
pub use ashpd::WindowIdentifier;
pub use portal::file_uri_to_path;
pub use portal::PortalBackend;
pub use x11::X11Backend;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("backend unavailable: {0}")]
    Unavailable(String),
    #[error("capture request failed: {0}")]
    Failed(String),
    #[error("post-capture crop failed: {0}")]
    Crop(#[from] CoreError),
}

#[async_trait]
pub trait CaptureBackend: Send + Sync {
    fn name(&self) -> &'static str;
    async fn capture(&self, request: CaptureRequest) -> Result<Frame, CaptureError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Auto,
    X11,
    Portal,
}

impl BackendKind {
    pub fn parse(s: &str) -> Result<Self, CaptureError> {
        match s {
            "auto" => Ok(Self::Auto),
            "x11" => Ok(Self::X11),
            "portal" => Ok(Self::Portal),
            other => Err(CaptureError::Unavailable(format!(
                "unknown backend '{other}' (expected auto|x11|portal)"
            ))),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::X11 => "x11",
            Self::Portal => "portal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionKind {
    Wayland,
    X11,
    Unknown,
}

impl SessionKind {
    pub fn detect() -> Self {
        match std::env::var("XDG_SESSION_TYPE").ok().as_deref() {
            Some("wayland") => Self::Wayland,
            Some("x11") => Self::X11,
            _ => {
                if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                    Self::Wayland
                } else if std::env::var_os("DISPLAY").is_some() {
                    Self::X11
                } else {
                    Self::Unknown
                }
            }
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Wayland => "wayland",
            Self::X11 => "x11",
            Self::Unknown => "unknown",
        }
    }
}

/// Ordered backend chain for `kind` in this session.
///
/// On Wayland the X11 backend is deliberately excluded from `Auto`: under a
/// Wayland session `$DISPLAY` is XWayland, whose root window is not the
/// compositor's framebuffer — capturing it would "succeed" with a black or
/// rootless image. Explicit `--backend x11` still tries it (mechanism smoke
/// test), the same way Phase 0 tested it.
pub fn backend_chain(kind: BackendKind, parent: Option<String>) -> Vec<Box<dyn CaptureBackend>> {
    // A parent window handle ("wayland:<exported-id>" / "x11:<xid>") lets
    // the portal associate its permission dialog with the focused app
    // window — required for sandboxed apps: GNOME refuses to show the
    // screenshot access dialog for unfocused window-less requests
    // ("Only the focused app is allowed...", Phase 0 sandbox finding).
    let portal = |interactive: bool| PortalBackend::new(interactive, parent.clone());
    match kind {
        BackendKind::X11 => vec![Box::new(X11Backend)],
        BackendKind::Portal => vec![Box::new(portal(false))],
        BackendKind::Auto => match SessionKind::detect() {
            SessionKind::X11 => vec![Box::new(X11Backend), Box::new(portal(false))],
            // Wayland: portal ONLY (interactive retry is Phase 1 app-layer
            // work). X11 is excluded — under Wayland $DISPLAY is XWayland,
            // whose rootless root can fail outright (observed Phase 0:
            // GetImage Match error) or worse, "succeed" with a bogus image.
            SessionKind::Wayland => vec![Box::new(portal(false))],
            SessionKind::Unknown => vec![Box::new(portal(false)), Box::new(X11Backend)],
        },
    }
}

pub struct CaptureOutcome {
    pub frame: Frame,
    pub backend: String,
    /// `"<backend>: <error>"` entries for every backend tried before success.
    pub attempts: Vec<String>,
    pub elapsed_ms: u128,
}

/// Try each backend in the chain until one succeeds. Every failure is
/// recorded in `attempts` of the successful outcome; if all fail, the
/// returned error contains the whole chain.
pub async fn capture_with_chain(
    request: CaptureRequest,
    kind: BackendKind,
) -> Result<CaptureOutcome, CaptureError> {
    capture_with_chain_parent(request, kind, None).await
}

/// Like `capture_with_chain`, but supplies a portal parent window handle
/// (see `backend_chain`). The GTK app obtains it from its focused window
/// via `ashpd::WindowIdentifier::from_native` and passes the Display form.
pub async fn capture_with_chain_parent(
    request: CaptureRequest,
    kind: BackendKind,
    parent: Option<String>,
) -> Result<CaptureOutcome, CaptureError> {
    let started = std::time::Instant::now();
    let mut attempts = Vec::new();
    for backend in backend_chain(kind, parent) {
        match backend.capture(request).await {
            Ok(frame) => {
                let name = frame.source.clone();
                return Ok(CaptureOutcome {
                    frame,
                    backend: name,
                    attempts,
                    elapsed_ms: started.elapsed().as_millis(),
                });
            }
            Err(e) => attempts.push(format!("{}: {e}", backend.name())),
        }
    }
    Err(CaptureError::Failed(format!(
        "all backends failed [{}]",
        attempts.join("; ")
    )))
}

/// Blocking entry point for the CLI spikes: drives the async chain on a
/// throwaway current-thread runtime (see module docs for Phase 1 caveat).
pub fn capture_blocking(
    request: CaptureRequest,
    kind: BackendKind,
) -> Result<CaptureOutcome, CaptureError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .enable_io()
        .build()
        .map_err(|e| CaptureError::Failed(format!("tokio runtime: {e}")))?;
    runtime.block_on(capture_with_chain(request, kind))
}

/// Apply a pixel-region request to a full frame captured by a backend.
pub fn apply_region(frame: Frame, request: CaptureRequest) -> Result<Frame, CaptureError> {
    match request {
        CaptureRequest::Full => Ok(frame),
        CaptureRequest::RegionPixels { x, y, w, h } => Ok(frame.crop_pixels(x, y, w, h)?),
    }
}
