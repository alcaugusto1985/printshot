// SPDX-License-Identifier: GPL-3.0-or-later
//! X11 backend: `GetImage` on the root window via pure-Rust `x11rb`
//! (no libX11 dependency — keeps the Flatpak build simple).
//!
//! Valid only in a real X11 session. Under Wayland, `$DISPLAY` points at
//! XWayland, whose root window does not contain the compositor framebuffer.

use async_trait::async_trait;
use printshot_core::{CaptureRequest, Frame, OutputInfo, RgbaImage};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat};
use x11rb::rust_connection::RustConnection;

use crate::{apply_region, CaptureBackend, CaptureError};

pub struct X11Backend;

#[async_trait]
impl CaptureBackend for X11Backend {
    fn name(&self) -> &'static str {
        "x11"
    }

    async fn capture(&self, request: CaptureRequest) -> Result<Frame, CaptureError> {
        let frame = self.capture_root()?;
        apply_region(frame, request)
    }
}

impl X11Backend {
    fn capture_root(&self) -> Result<Frame, CaptureError> {
        let (conn, screen_num): (RustConnection, usize) = x11rb::connect(None)
            .map_err(|e| CaptureError::Unavailable(format!("x11 connect: {e}")))?;
        let root = conn.setup().roots[screen_num].root;
        let geom = conn
            .get_geometry(root)
            .map_err(|e| CaptureError::Failed(format!("x11 get_geometry: {e}")))?
            .reply()
            .map_err(|e| CaptureError::Failed(format!("x11 get_geometry reply: {e}")))?;
        let (w, h) = (geom.width as u32, geom.height as u32);
        if w == 0 || h == 0 {
            return Err(CaptureError::Failed(format!("x11 root geometry {w}x{h}")));
        }
        let reply = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                root,
                geom.x,
                geom.y,
                geom.width,
                geom.height,
                u32::MAX,
            )
            .map_err(|e| CaptureError::Failed(format!("x11 get_image: {e}")))?
            .reply()
            .map_err(|e| CaptureError::Failed(format!("x11 get_image reply: {e}")))?;

        let lsb_first =
            conn.setup().image_byte_order == x11rb::protocol::xproto::ImageOrder::LSB_FIRST;
        let data = bgra_to_rgba(&reply.data, w, h, reply.depth, lsb_first)?;
        Ok(Frame {
            image: RgbaImage::new(w, h, data).map_err(|e| CaptureError::Failed(e.to_string()))?,
            outputs: vec![OutputInfo {
                // X11 root logical coords == pixels for the virtual screen.
                logical_x: 0,
                logical_y: 0,
                logical_width: w,
                logical_height: h,
                scale: 1.0,
                image_x: 0,
                image_y: 0,
                image_width: w,
                image_height: h,
            }],
            source: "x11".into(),
        })
    }
}

/// Convert a GetImage reply (BGRX/XRGB depending on byte order and depth)
/// to packed RGBA8. Handles 4-byte pixels and scanline padding defensively;
/// anything else is reported instead of being silently mis-decoded.
fn bgra_to_rgba(
    data: &[u8],
    w: u32,
    h: u32,
    depth: u8,
    lsb_first: bool,
) -> Result<Vec<u8>, CaptureError> {
    let (w, h) = (w as usize, h as usize);
    let pixels = w
        .checked_mul(h)
        .ok_or_else(|| CaptureError::Failed("size overflow".into()))?;
    let (bytes_per_pixel, stride) =
        if data.len() >= pixels * 4 && data.len() % h == 0 && data.len() / h >= w * 4 {
            (4usize, data.len() / h)
        } else if data.len() >= pixels * 3 && data.len() % h == 0 && data.len() / h >= w * 3 {
            (3usize, data.len() / h)
        } else {
            return Err(CaptureError::Failed(format!(
                "unexpected GetImage payload {} bytes for {w}x{h} depth {depth}",
                data.len()
            )));
        };

    let mut out = Vec::with_capacity(pixels * 4);
    for row in 0..h {
        for col in 0..w {
            let i = row * stride + col * bytes_per_pixel;
            let (r, g, b) = if bytes_per_pixel == 3 {
                // Packed BGR triplets (depth 24 without the pad byte).
                (data[i + 2], data[i + 1], data[i])
            } else if lsb_first {
                // Little-endian 32-bit pixel 0xXXRRGGBB in memory: B,G,R,X.
                (data[i + 2], data[i + 1], data[i])
            } else {
                // MSB-first: X,R,G,B.
                (data[i + 1], data[i + 2], data[i + 3])
            };
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_lsb_bgrx_to_rgba() {
        let data = [10u8, 20, 30, 99, 40, 50, 60, 99];
        assert_eq!(
            bgra_to_rgba(&data, 2, 1, 24, true).unwrap(),
            vec![30, 20, 10, 255, 60, 50, 40, 255]
        );
    }

    #[test]
    fn converts_msb_xrgb_to_rgba() {
        let data = [99u8, 30, 20, 10];
        assert_eq!(
            bgra_to_rgba(&data, 1, 1, 24, false).unwrap(),
            vec![30, 20, 10, 255]
        );
    }

    #[test]
    fn rejects_truncated_payload() {
        assert!(bgra_to_rgba(&[1, 2, 3], 2, 2, 24, true).is_err());
    }
}
