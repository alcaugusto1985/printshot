// SPDX-License-Identifier: GPL-3.0-or-later
//! xdg-desktop-portal backend (`org.freedesktop.portal.Screenshot`).
//!
//! This is the universal Wayland path (GNOME, KDE, COSMIC): the compositor
//! hands us a full-screen still, and the selection UI runs on top of the
//! frozen image (freeze-then-select), so no compositor region-selection
//! protocol is assumed.
//!
//! Phase 0 finding: the response is a URI only. It carries no output
//! geometry, scale or window rectangles — the app layer must supply those
//! from GDK monitors before cropping in logical coordinates.

use ashpd::desktop::screenshot::ScreenshotProxy;
use ashpd::desktop::screenshot::{AvailableTargets, Screenshot};
use ashpd::WindowIdentifier;
use async_trait::async_trait;
use printshot_core::{CaptureRequest, Frame, RgbaImage};

use crate::{apply_region, CaptureBackend, CaptureError};

pub struct PortalBackend {
    interactive: bool,
    /// Parent window handle ("wayland:<id>" / "x11:<xid>") from the app's
    /// focused GTK window, when available. See `crate::backend_chain`.
    parent: Option<String>,
}

impl PortalBackend {
    pub fn new(interactive: bool, parent: Option<String>) -> Self {
        Self {
            interactive,
            parent,
        }
    }
    /// `interactive=false`: no portal dialog of our own (GNOME/KDE return a
    /// plain fullscreen still). First-use permission may still prompt at
    /// the compositor level and grant a restore token; the retry-with-
    /// interactive flow is Phase 1 app-layer work.
    pub fn non_interactive() -> Self {
        Self::new(false, None)
    }
    pub fn interactive() -> Self {
        Self::new(true, None)
    }
}

/// Parse a parent handle in Display form ("wayland:<exported-id>" or
/// "x11:<xid>") into an `ashpd::WindowIdentifier`.
fn parse_parent_handle(handle: &str) -> Option<WindowIdentifier> {
    if let Some(id) = handle.strip_prefix("wayland:") {
        Some(WindowIdentifier::from_xdg_foreign_exported(id.to_string()))
    } else if let Some(xid) = handle.strip_prefix("x11:") {
        xid.parse::<std::os::raw::c_ulong>()
            .ok()
            .map(WindowIdentifier::from_xid)
    } else {
        None
    }
}

#[async_trait]
impl CaptureBackend for PortalBackend {
    fn name(&self) -> &'static str {
        "portal"
    }

    async fn capture(&self, request: CaptureRequest) -> Result<Frame, CaptureError> {
        let proxy = ScreenshotProxy::new()
            .await
            .map_err(|e| CaptureError::Unavailable(format!("portal proxy: {e}")))?;

        // Informational only — logged by callers via the error chain if the
        // request fails. Failure to read targets must not sink a capture.
        let _targets: Option<AvailableTargets> = proxy.available_targets().await.ok();

        let parent = self.parent.as_deref().and_then(parse_parent_handle);
        let portal_request = Screenshot::request()
            .identifier(parent)
            .interactive(self.interactive)
            .modal(false)
            .send()
            .await
            .map_err(|e| CaptureError::Failed(format!("portal screenshot send: {e}")))?;
        let response = portal_request
            .response()
            .map_err(|e| CaptureError::Failed(format!("portal screenshot response: {e}")))?;

        let uri = response.uri().as_str().to_string();
        let frame = load_uri_image(uri)?;
        apply_region(frame, request)
    }
}

/// Convert a `file://` portal URI to a local path (percent-decoded).
/// Returns None for non-file URIs. Used by screenshot results and by
/// the app's FileChooser save flow.
pub fn file_uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let path = uri.strip_prefix("file://")?;
    // Percent-encoding in portal URIs is rare (paths under ~/.cache), but a
    // literal '%' in a username would corrupt the path if left encoded.
    Some(std::path::PathBuf::from(percent_decode(path)))
}

fn load_uri_image(uri: String) -> Result<Frame, CaptureError> {
    let decoded = file_uri_to_path(&uri)
        .ok_or_else(|| CaptureError::Failed(format!("portal returned non-file URI: {uri}")))?;
    let decoded = decoded.display().to_string();
    let img = image::ImageReader::open(&decoded)
        .map_err(|e| CaptureError::Failed(format!("open portal image {decoded}: {e}")))?
        .decode()
        .map_err(|e| CaptureError::Failed(format!("decode portal image: {e}")))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Ok(Frame {
        image: RgbaImage::new(w, h, rgba.into_raw())
            .map_err(|e| CaptureError::Failed(e.to_string()))?,
        outputs: Vec::new(), // unknown from portal — see module docs
        source: "portal".into(),
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decodes_common_escapes() {
        assert_eq!(percent_decode("/tmp/a%20b.png"), "/tmp/a b.png");
        assert_eq!(percent_decode("/tmp/plain.png"), "/tmp/plain.png");
        assert_eq!(percent_decode("/tmp/100%.png"), "/tmp/100%.png");
    }
}
