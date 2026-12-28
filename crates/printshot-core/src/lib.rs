// SPDX-License-Identifier: GPL-3.0-or-later
//! Core types shared by capture backends, the editor and exporters.
//!
//! Phase 0 scope: the frozen frame produced by a capture backend, the
//! logical->pixel mapping for fractional scaling, and PNG/WebP encoding.
//! The vector annotation model (`Document`, commands) lands in Phase 1;
//! `Frame` here is the immutable base image it will render on top of.

use std::path::Path;

use thiserror::Error;

pub mod config;
pub mod editor;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid image buffer: {0}")]
    InvalidBuffer(String),
    #[error("rect {x},{y} {w}x{h} outside {bound_w}x{bound_h} image")]
    RectOutOfBounds {
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        bound_w: u32,
        bound_h: u32,
    },
    #[error("image encode/decode failed: {0}")]
    Image(String),
}

/// Encoded image format for saved files. Clipboard always uses PNG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Png,
    WebP,
}

impl ExportFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::WebP => "webp",
        }
    }
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "webp" => Some(Self::WebP),
            _ => None,
        }
    }
    /// Infer format from a path's extension, if it has a known one.
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Self::from_extension)
    }
}

impl std::str::FromStr for ExportFormat {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::from_extension(s).ok_or_else(|| format!("unknown format '{s}' (expected png|webp)"))
    }
}

/// An RGBA8 image, row-major, no padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, CoreError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| CoreError::InvalidBuffer("dimensions overflow".into()))?;
        if data.len() != expected {
            return Err(CoreError::InvalidBuffer(format!(
                "expected {expected} bytes for {width}x{height} RGBA, got {}",
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn encode_webp(&self) -> Result<Vec<u8>, CoreError> {
        use image::ImageEncoder;
        let img = image::RgbaImage::from_raw(self.width, self.height, self.data.clone())
            .ok_or_else(|| CoreError::InvalidBuffer("from_raw rejected buffer".into()))?;
        let mut out = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut out)
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                image::ColorType::Rgba8.into(),
            )
            .map_err(|e| CoreError::Image(e.to_string()))?;
        Ok(out)
    }

    pub fn encode(&self, format: ExportFormat) -> Result<Vec<u8>, CoreError> {
        match format {
            ExportFormat::Png => self.encode_png(),
            ExportFormat::WebP => self.encode_webp(),
        }
    }

    pub fn save_encoded(&self, path: &Path, format: ExportFormat) -> Result<(), CoreError> {
        std::fs::write(path, self.encode(format)?).map_err(|e| CoreError::Image(e.to_string()))
    }

    pub fn save_png(&self, path: &Path) -> Result<(), CoreError> {
        image::RgbaImage::from_raw(self.width, self.height, self.data.clone())
            .ok_or_else(|| CoreError::InvalidBuffer("from_raw rejected buffer".into()))?
            .save(path)
            .map_err(|e| CoreError::Image(e.to_string()))
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, CoreError> {
        use image::ImageEncoder;
        let img = image::RgbaImage::from_raw(self.width, self.height, self.data.clone())
            .ok_or_else(|| CoreError::InvalidBuffer("from_raw rejected buffer".into()))?;
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                image::ColorType::Rgba8.into(),
            )
            .map_err(|e| CoreError::Image(e.to_string()))?;
        Ok(out)
    }

    /// Crop a pixel rect. Fails if the rect is (partially) outside the image:
    /// silently clipping hides scaling bugs, which matter most on HiDPI.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Result<RgbaImage, CoreError> {
        if w == 0
            || h == 0
            || x.checked_add(w).map_or(true, |r| r > self.width)
            || y.checked_add(h).map_or(true, |r| r > self.height)
        {
            return Err(CoreError::RectOutOfBounds {
                x,
                y,
                w,
                h,
                bound_w: self.width,
                bound_h: self.height,
            });
        }
        let stride = self.width as usize * 4;
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let start = row as usize * stride + x as usize * 4;
            data.extend_from_slice(&self.data[start..start + w as usize * 4]);
        }
        RgbaImage::new(w, h, data)
    }
}

/// Geometry of one physical output, in logical (compositor) coordinates.
///
/// Backends fill this when they know it (X11 root: logical == pixels,
/// scale 1.0). The screenshot portal returns only a URI — no geometry — so
/// portal frames carry `outputs = vec![]` until the app layer enriches them
/// from GDK monitors. Recorded as a Phase 0 finding: never invent geometry
/// in the capture layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputInfo {
    pub logical_x: i32,
    pub logical_y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    /// Pixels per logical unit for this output (1.0, 1.25, 1.5, 2.0, ...).
    pub scale: f64,
    /// This output's pixel rectangle inside the (possibly stitched) frame
    /// image: origin offset + size. `(0, 0)` for single-image frames.
    pub image_x: u32,
    pub image_y: u32,
    pub image_width: u32,
    pub image_height: u32,
}

impl OutputInfo {
    /// Map a logical rect (relative to this output's origin) to pixel
    /// coordinates of the captured image. Rounds outward so a selection
    /// never misses an edge pixel.
    pub fn logical_to_pixel_rect(
        &self,
        lx: u32,
        ly: u32,
        lw: u32,
        lh: u32,
    ) -> (u32, u32, u32, u32) {
        let s = self.scale;
        let x = (lx as f64 * s).floor() as u32;
        let y = (ly as f64 * s).floor() as u32;
        let w = (((lx + lw) as f64 * s).ceil() as u32).saturating_sub(x);
        let h = (((ly + lh) as f64 * s).ceil() as u32).saturating_sub(y);
        (x, y, w, h)
    }

    /// Like `logical_to_pixel_rect`, but in coordinates of the (possibly
    /// stitched) frame image: includes this output's image offset.
    pub fn frame_pixel_rect(&self, lx: u32, ly: u32, lw: u32, lh: u32) -> (u32, u32, u32, u32) {
        let (x, y, w, h) = self.logical_to_pixel_rect(lx, ly, lw, lh);
        (self.image_x + x, self.image_y + y, w, h)
    }
}

/// Logical geometry of one monitor, as reported by the app layer (GDK
/// monitors on the `gui` path). The capture layer cannot know this for
/// portal frames — the portal returns a URI only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorGeometry {
    pub logical_x: i32,
    pub logical_y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    /// Compositor scale factor reported for this monitor (informational;
    /// the effective image scale is derived in `enrich_outputs`).
    pub scale_factor: f64,
}

/// Build `OutputInfo`s for a stitched capture image from monitor geometry.
///
/// The portal returns one image for the whole virtual desktop. Assuming a
/// uniform effective scale across outputs (true when all monitors share a
/// scale factor, and the Sprint A model), the effective scale is
/// `image_width / total_logical_width` and each output's pixel rectangle is
/// its logical rectangle offset from the virtual origin by that scale,
/// rounded outward and clamped to the image. Mixed-scale stitching is an
/// approximation under this model — revisit if per-output portal images
/// or ScreenCast pipes become available. Returns empty for no monitors.
pub fn enrich_outputs(
    image_width: u32,
    image_height: u32,
    monitors: &[MonitorGeometry],
) -> Vec<OutputInfo> {
    if monitors.is_empty() || image_width == 0 || image_height == 0 {
        return Vec::new();
    }
    let origin_x = monitors.iter().map(|m| m.logical_x).min().unwrap_or(0);
    let origin_y = monitors.iter().map(|m| m.logical_y).min().unwrap_or(0);
    let total_w = monitors
        .iter()
        .map(|m| m.logical_x + m.logical_width as i32 - origin_x)
        .max()
        .unwrap_or(0) as f64;
    let total_h = monitors
        .iter()
        .map(|m| m.logical_y + m.logical_height as i32 - origin_y)
        .max()
        .unwrap_or(0) as f64;
    if total_w <= 0.0 || total_h <= 0.0 {
        return Vec::new();
    }
    let scale_x = image_width as f64 / total_w;
    let scale_y = image_height as f64 / total_h;
    monitors
        .iter()
        .map(|m| {
            let px0 = (((m.logical_x - origin_x) as f64) * scale_x)
                .round()
                .clamp(0.0, image_width as f64) as u32;
            let px1 = (((m.logical_x + m.logical_width as i32 - origin_x) as f64) * scale_x)
                .round()
                .clamp(px0 as f64, image_width as f64) as u32;
            let py0 = (((m.logical_y - origin_y) as f64) * scale_y)
                .round()
                .clamp(0.0, image_height as f64) as u32;
            let py1 = (((m.logical_y + m.logical_height as i32 - origin_y) as f64) * scale_y)
                .round()
                .clamp(py0 as f64, image_height as f64) as u32;
            OutputInfo {
                logical_x: m.logical_x,
                logical_y: m.logical_y,
                logical_width: m.logical_width,
                logical_height: m.logical_height,
                scale: scale_x,
                image_x: px0,
                image_y: py0,
                image_width: px1 - px0,
                image_height: py1 - py0,
            }
        })
        .collect()
}

/// What to capture. Phase 0: full frame, optionally cropped to a pixel
/// rect afterwards (equivalent for freeze-then-select). Active-window
/// geometry lands in Phase 1 (X11 `_NET_ACTIVE_WINDOW`, portal interactive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureRequest {
    Full,
    RegionPixels { x: u32, y: u32, w: u32, h: u32 },
}

/// A frozen capture: one image plus whatever output geometry is known.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub image: RgbaImage,
    pub outputs: Vec<OutputInfo>,
    /// Short backend identifier that produced this frame, e.g. "x11", "portal".
    pub source: String,
}

impl Frame {
    pub fn crop_pixels(&self, x: u32, y: u32, w: u32, h: u32) -> Result<Frame, CoreError> {
        Ok(Frame {
            image: self.image.crop(x, y, w, h)?,
            outputs: Vec::new(),
            source: self.source.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32) -> RgbaImage {
        RgbaImage::new(w, h, vec![7u8; (w * h * 4) as usize]).unwrap()
    }

    #[test]
    fn new_rejects_wrong_len() {
        assert!(RgbaImage::new(2, 2, vec![0; 3]).is_err());
    }

    #[test]
    fn crop_copies_expected_region() {
        // 4x1 image, pixel i is [i,0,0,255]
        let mut data = Vec::new();
        for i in 0..4u8 {
            data.extend_from_slice(&[i, 0, 0, 255]);
        }
        let im = RgbaImage::new(4, 1, data).unwrap();
        let c = im.crop(1, 0, 2, 1).unwrap();
        assert_eq!(c.data, vec![1, 0, 0, 255, 2, 0, 0, 255]);
    }

    #[test]
    fn encode_webp_has_riff_magic_and_format_inference() {
        let bytes = img(4, 4).encode_webp().unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WEBP");
        assert_eq!(
            ExportFormat::from_path(Path::new("a/b.WEBP")),
            Some(ExportFormat::WebP)
        );
        assert_eq!(ExportFormat::from_path(Path::new("a/b.tiff")), None);
    }

    #[test]
    fn crop_rejects_out_of_bounds() {
        assert!(img(4, 4).crop(3, 0, 2, 1).is_err());
        assert!(img(4, 4).crop(0, 0, 0, 1).is_err());
    }

    #[test]
    fn fractional_scale_rounds_outward() {
        let o = OutputInfo {
            logical_x: 0,
            logical_y: 0,
            logical_width: 800,
            logical_height: 600,
            scale: 1.25,
            image_x: 0,
            image_y: 0,
            image_width: 1000,
            image_height: 750,
        };
        // 10..110 logical -> 12.5..137.5 px -> floor/ceil => x=12, w=126
        assert_eq!(
            o.logical_to_pixel_rect(10, 10, 100, 100),
            (12, 12, 126, 126)
        );
        // Full logical extent lands exactly on the image extent.
        assert_eq!(o.logical_to_pixel_rect(0, 0, 800, 600), (0, 0, 1000, 750));
    }

    fn mon(x: i32, y: i32, w: u32, h: u32) -> MonitorGeometry {
        MonitorGeometry {
            logical_x: x,
            logical_y: y,
            logical_width: w,
            logical_height: h,
            scale_factor: 1.0,
        }
    }

    #[test]
    fn enrich_single_monitor_at_125_percent() {
        let out = enrich_outputs(2400, 1350, &[mon(0, 0, 1920, 1080)]);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].image_width, out[0].image_height), (2400, 1350));
        assert!((out[0].scale - 1.25).abs() < 1e-9);
    }

    #[test]
    fn enrich_two_monitors_different_heights() {
        // The Phase 0 dev machine: 1920x1080 + 1366x768 side by side,
        // stitched portal image 3286x1080 at scale 1.0.
        let out = enrich_outputs(
            3286,
            1080,
            &[mon(0, 0, 1920, 1080), mon(1920, 0, 1366, 768)],
        );
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].image_width, out[0].image_height), (1920, 1080));
        assert_eq!((out[1].image_width, out[1].image_height), (1366, 768));
        // Second monitor's image offset inside the stitched frame is
        // x=1920; a full-output logical rect maps there in frame coords.
        assert_eq!((out[1].image_x, out[1].image_y), (1920, 0));
        assert_eq!(
            out[1].frame_pixel_rect(0, 0, 1366, 768),
            (1920, 0, 1366, 768)
        );
    }

    #[test]
    fn enrich_negative_origin_offsets_to_zero() {
        // Monitor left of primary: logical x=-1920 must land at pixel 0.
        let out = enrich_outputs(
            3286,
            1080,
            &[mon(-1920, 0, 1920, 1080), mon(0, 0, 1366, 768)],
        );
        assert_eq!((out[0].image_width, out[0].image_height), (1920, 1080));
        assert_eq!((out[1].image_width, out[1].image_height), (1366, 768));
        assert_eq!((out[0].image_x, out[1].image_x), (0, 1920));
    }

    #[test]
    fn enrich_empty_monitors_is_empty() {
        assert!(enrich_outputs(800, 600, &[]).is_empty());
    }
}
