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
use async_trait::async_trait;
use printshot_core::{CaptureRequest, Frame, RgbaImage};

use crate::{apply_region, CaptureBackend, CaptureError};

pub struct PortalBackend {
    interactive: bool,
}

impl PortalBackend {
    /// `interactive=false`: no portal dialog of our own (GNOME/KDE return a
    /// plain fullscreen still). First-use permission may still prompt at
    /// the compositor level and grant a restore token; the retry-with-
    /// interactive flow is Phase 1 app-layer work.
    pub fn non_interactive() -> Self {
        Self { interactive: false }
    }
    pub fn interactive() -> Self {
        Self { interactive: true }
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

        let portal_request = Screenshot::request()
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

fn load_uri_image(uri: String) -> Result<Frame, CaptureError> {
    let path = uri
        .strip_prefix("file://")
        .ok_or_else(|| CaptureError::Failed(format!("portal returned non-file URI: {uri}")))?;
    // Percent-encoding in portal URIs is rare (paths under ~/.cache), but a
    // literal '%' in a username would corrupt the path if left encoded.
    let decoded = percent_decode(path);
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
