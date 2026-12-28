// SPDX-License-Identifier: GPL-3.0-or-later
//! Non-destructive annotation document (Sprint B foundation).
//!
//! A `Document` keeps the captured base image immutable and a list of
//! vector annotations on top of it. Rendering (interactive or export)
//! always paints base-then-objects through the same code path, so what
//! the editor shows is what gets exported. Coordinates for annotations
//! are in *base-image pixels*; the app layer maps widget/logical
//! coordinates into image pixels (via `OutputInfo`) when creating them.
//!
//! Text is rendered with Cairo's toy text API for now (family + size);
//! full Pango shaping is a later refinement.

use std::path::Path;

use thiserror::Error;

use crate::{CoreError, RgbaImage};

#[derive(Debug, Error)]
pub enum EditorError {
    #[error("annotation object {0} not found")]
    ObjectNotFound(u64),
    #[error("cairo surface failed: {0}")]
    Surface(String),
    #[error(transparent)]
    Core(#[from] CoreError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const RED: Self = Self {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    pub const GREEN: Self = Self {
        r: 0,
        g: 200,
        b: 0,
        a: 255,
    };
    pub const BLUE: Self = Self {
        r: 30,
        g: 100,
        b: 255,
        a: 255,
    };
    pub const YELLOW: Self = Self {
        r: 255,
        g: 235,
        b: 0,
        a: 255,
    };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    /// Translucent yellow for highlight strokes.
    pub const HIGHLIGHT: Self = Self {
        r: 255,
        g: 235,
        b: 0,
        a: 90,
    };

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parse "#rrggbb" or "#rrggbbaa" (leading '#' optional).
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#').unwrap_or(s);
        let parse = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
        match s.len() {
            6 => Some(Self {
                r: parse(0)?,
                g: parse(2)?,
                b: parse(4)?,
                a: 255,
            }),
            8 => Some(Self {
                r: parse(0)?,
                g: parse(2)?,
                b: parse(4)?,
                a: parse(6)?,
            }),
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    fn apply(self, ctx: &cairo::Context) {
        ctx.set_source_rgba(
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
            self.a as f64 / 255.0,
        );
    }
}

pub type ObjectId = u64;

#[derive(Debug, Clone, PartialEq)]
pub enum Annotation {
    Arrow {
        from: (f64, f64),
        to: (f64, f64),
        color: RgbaColor,
        width: f64,
    },
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        stroke: RgbaColor,
        fill: Option<RgbaColor>,
        width: f64,
    },
    Line {
        from: (f64, f64),
        to: (f64, f64),
        color: RgbaColor,
        width: f64,
    },
    /// Translucent filled rectangle (marker/highlight).
    Highlight {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: RgbaColor,
    },
    Freehand {
        points: Vec<(f64, f64)>,
        color: RgbaColor,
        width: f64,
    },
    Text {
        pos: (f64, f64),
        text: String,
        font_family: String,
        font_size: f64,
        color: RgbaColor,
    },
}

impl Annotation {
    /// Rough bounding box (x, y, w, h) in image pixels.
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        match self {
            Self::Arrow {
                from, to, width, ..
            }
            | Self::Line {
                from, to, width, ..
            } => {
                let pad = width / 2.0 + 8.0; // room for the arrow head
                let x = from.0.min(to.0) - pad;
                let y = from.1.min(to.1) - pad;
                (
                    x,
                    y,
                    (from.0.max(to.0) - x + pad).max(0.0),
                    (from.1.max(to.1) - y + pad).max(0.0),
                )
            }
            Self::Rect {
                x, y, w, h, width, ..
            } => {
                let pad = width / 2.0;
                (x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad)
            }
            Self::Highlight { x, y, w, h, .. } => (*x, *y, *w, *h),
            Self::Freehand { points, width, .. } => {
                if points.is_empty() {
                    return (0.0, 0.0, 0.0, 0.0);
                }
                let pad = width / 2.0;
                let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min) - pad;
                let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min) - pad;
                let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max) + pad;
                let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max) + pad;
                (min_x, min_y, max_x - min_x, max_y - min_y)
            }
            Self::Text {
                pos,
                text,
                font_size,
                ..
            } => {
                // Approximation; toy text metrics are not exact.
                (
                    pos.0,
                    pos.1 - *font_size,
                    text.chars().count() as f64 * font_size * 0.6,
                    *font_size,
                )
            }
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        match self {
            Self::Arrow { from, to, .. } | Self::Line { from, to, .. } => {
                from.0 += dx;
                from.1 += dy;
                to.0 += dx;
                to.1 += dy;
            }
            Self::Rect { x, y, .. } | Self::Highlight { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Self::Freehand { points, .. } => {
                for p in points.iter_mut() {
                    p.0 += dx;
                    p.1 += dy;
                }
            }
            Self::Text { pos, .. } => {
                pos.0 += dx;
                pos.1 += dy;
            }
        }
    }
}

/// Convert our RGBA8 image to a Cairo ARGB32 surface (opaque pixels,
/// so no premultiplication math is needed beyond channel order).
/// Shared with the app layer's selection rendering.
pub fn rgba_to_cairo_surface(img: &RgbaImage) -> Result<cairo::ImageSurface, EditorError> {
    let mut surf =
        cairo::ImageSurface::create(cairo::Format::ARgb32, img.width as i32, img.height as i32)
            .map_err(|e| EditorError::Surface(e.to_string()))?;
    {
        let stride = surf.stride() as usize;
        let mut data = surf
            .data()
            .map_err(|e| EditorError::Surface(e.to_string()))?;
        for row in 0..img.height as usize {
            for col in 0..img.width as usize {
                let src = (row * img.width as usize + col) * 4;
                let dst = row * stride + col * 4;
                data[dst] = img.data[src + 2]; // B
                data[dst + 1] = img.data[src + 1]; // G
                data[dst + 2] = img.data[src]; // R
                data[dst + 3] = 255;
            }
        }
    }
    surf.mark_dirty();
    Ok(surf)
}

fn surface_to_rgba(
    surf: &mut cairo::ImageSurface,
    width: u32,
    height: u32,
) -> Result<RgbaImage, EditorError> {
    let stride = surf.stride() as usize;
    let data = surf
        .data()
        .map_err(|e| EditorError::Surface(e.to_string()))?;
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height as usize {
        for col in 0..width as usize {
            let i = row * stride + col * 4;
            out.extend_from_slice(&[data[i + 2], data[i + 1], data[i], 255]);
        }
    }
    RgbaImage::new(width, height, out).map_err(EditorError::from)
}

/// A captured base image plus its vector annotations, in paint order.
#[derive(Clone)]
pub struct Document {
    base: RgbaImage,
    base_surface: cairo::ImageSurface,
    objects: Vec<(ObjectId, Annotation)>,
    next_id: ObjectId,
}

impl Document {
    pub fn new(base: RgbaImage) -> Result<Self, EditorError> {
        let base_surface = rgba_to_cairo_surface(&base)?;
        Ok(Self {
            base,
            base_surface,
            objects: Vec::new(),
            next_id: 1,
        })
    }

    pub fn base(&self) -> &RgbaImage {
        &self.base
    }

    pub fn objects(&self) -> &[(ObjectId, Annotation)] {
        &self.objects
    }

    pub fn get(&self, id: ObjectId) -> Option<&Annotation> {
        self.objects
            .iter()
            .find(|(oid, _)| *oid == id)
            .map(|(_, a)| a)
    }

    pub fn add(&mut self, ann: Annotation) -> ObjectId {
        let id = self.next_id;
        self.next_id += 1;
        self.objects.push((id, ann));
        id
    }

    pub fn remove(&mut self, id: ObjectId) -> Option<(usize, Annotation)> {
        let pos = self.objects.iter().position(|(oid, _)| *oid == id)?;
        let (_, ann) = self.objects.remove(pos);
        Some((pos, ann))
    }

    pub fn translate(&mut self, id: ObjectId, dx: f64, dy: f64) -> Result<(), EditorError> {
        let (_, ann) = self
            .objects
            .iter_mut()
            .find(|(oid, _)| *oid == id)
            .ok_or(EditorError::ObjectNotFound(id))?;
        ann.translate(dx, dy);
        Ok(())
    }

    /// Paint base + annotations onto `ctx`. The context transform and
    /// target surface geometry are the caller's responsibility; painting
    /// happens in base-image pixel coordinates.
    pub fn render(&self, ctx: &cairo::Context) {
        let _ = ctx.set_source_surface(&self.base_surface, 0.0, 0.0);
        let _ = ctx.paint();
        for (_, ann) in &self.objects {
            render_annotation(ctx, ann);
        }
    }

    /// Render the whole document to a fresh RGBA image (export path).
    pub fn render_to_rgba(&self) -> Result<RgbaImage, EditorError> {
        let mut surf = cairo::ImageSurface::create(
            cairo::Format::ARgb32,
            self.base.width as i32,
            self.base.height as i32,
        )
        .map_err(|e| EditorError::Surface(e.to_string()))?;
        {
            let ctx =
                cairo::Context::new(&surf).map_err(|e| EditorError::Surface(e.to_string()))?;
            self.render(&ctx);
        }
        surface_to_rgba(&mut surf, self.base.width, self.base.height)
    }

    pub fn export_png(&self, path: &Path) -> Result<(), EditorError> {
        Ok(self.render_to_rgba()?.save_png(path)?)
    }
}

fn stroke_line(
    ctx: &cairo::Context,
    from: (f64, f64),
    to: (f64, f64),
    color: RgbaColor,
    width: f64,
) {
    color.apply(ctx);
    ctx.set_line_width(width.max(0.1));
    ctx.set_line_cap(cairo::LineCap::Round);
    ctx.set_line_join(cairo::LineJoin::Round);
    ctx.move_to(from.0, from.1);
    ctx.line_to(to.0, to.1);
    let _ = ctx.stroke();
}

/// Paint a single annotation (also used by the editor to draw the
/// in-progress preview shape before it is committed to history).
pub fn render_annotation(ctx: &cairo::Context, ann: &Annotation) {
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
        } => {
            stroke_line(ctx, *from, *to, *color, *width);
            let angle = (to.1 - from.1).atan2(to.0 - from.0);
            let head_len = (width * 4.0).max(12.0);
            for offset in [0.45f64, -0.45] {
                let a = angle + std::f64::consts::PI + offset;
                let p = (to.0 + head_len * a.cos(), to.1 + head_len * a.sin());
                stroke_line(ctx, *to, p, *color, *width);
            }
        }
        Annotation::Line {
            from,
            to,
            color,
            width,
        } => stroke_line(ctx, *from, *to, *color, *width),
        Annotation::Rect {
            x,
            y,
            w,
            h,
            stroke,
            fill,
            width,
        } => {
            ctx.rectangle(*x, *y, *w, *h);
            if let Some(fill_color) = fill {
                fill_color.apply(ctx);
                let _ = ctx.fill_preserve();
            }
            stroke.apply(ctx);
            ctx.set_line_width(width.max(0.1));
            let _ = ctx.stroke();
        }
        Annotation::Highlight { x, y, w, h, color } => {
            color.apply(ctx);
            ctx.rectangle(*x, *y, *w, *h);
            let _ = ctx.fill();
        }
        Annotation::Freehand {
            points,
            color,
            width,
        } => {
            color.apply(ctx);
            ctx.set_line_width(width.max(0.1));
            ctx.set_line_cap(cairo::LineCap::Round);
            ctx.set_line_join(cairo::LineJoin::Round);
            if points.len() == 1 {
                let (x, y) = points[0];
                ctx.arc(
                    x,
                    y,
                    (width / 2.0).max(0.5),
                    0.0,
                    2.0 * std::f64::consts::PI,
                );
                let _ = ctx.fill();
            } else if points.len() >= 2 {
                ctx.move_to(points[0].0, points[0].1);
                for p in &points[1..] {
                    ctx.line_to(p.0, p.1);
                }
                let _ = ctx.stroke();
            }
        }
        Annotation::Text {
            pos,
            text,
            font_family,
            font_size,
            color,
        } => {
            color.apply(ctx);
            ctx.select_font_face(
                font_family,
                cairo::FontSlant::Normal,
                cairo::FontWeight::Normal,
            );
            ctx.set_font_size(*font_size);
            ctx.move_to(pos.0, pos.1);
            let _ = ctx.show_text(text);
        }
    }
}

enum AppliedCommand {
    Added {
        id: ObjectId,
        ann: Annotation,
    },
    Removed {
        id: ObjectId,
        ann: Annotation,
        index: usize,
    },
    Moved {
        id: ObjectId,
        dx: f64,
        dy: f64,
    },
}

/// Undo/redo history over a `Document`. The editor UI records an
/// operation when a gesture finishes (add on stroke end, move on drop).
pub struct History {
    document: Document,
    undo_stack: Vec<AppliedCommand>,
    redo_stack: Vec<AppliedCommand>,
}

impl History {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    /// Direct mutable access for live drags; pair with `record_move`
    /// on drop so the gesture becomes a single undoable command.
    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// Record a move that was already applied live via `document_mut`.
    /// Returns false for unknown ids or zero deltas.
    pub fn record_move(&mut self, id: ObjectId, dx: f64, dy: f64) -> bool {
        if (dx == 0.0 && dy == 0.0) || self.document.get(id).is_none() {
            return false;
        }
        self.undo_stack.push(AppliedCommand::Moved { id, dx, dy });
        self.redo_stack.clear();
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn add(&mut self, ann: Annotation) -> ObjectId {
        let id = self.document.add(ann.clone());
        self.undo_stack.push(AppliedCommand::Added { id, ann });
        self.redo_stack.clear();
        id
    }

    pub fn remove(&mut self, id: ObjectId) -> bool {
        match self.document.remove(id) {
            Some((index, ann)) => {
                self.undo_stack
                    .push(AppliedCommand::Removed { id, ann, index });
                self.redo_stack.clear();
                true
            }
            None => false,
        }
    }

    pub fn translate_by(&mut self, id: ObjectId, dx: f64, dy: f64) -> Result<(), EditorError> {
        self.document.translate(id, dx, dy)?;
        self.undo_stack.push(AppliedCommand::Moved { id, dx, dy });
        self.redo_stack.clear();
        Ok(())
    }

    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        match &cmd {
            AppliedCommand::Added { id, .. } => {
                let _ = self.document.remove(*id);
            }
            AppliedCommand::Removed { id, ann, index } => {
                let idx = (*index).min(self.document.objects.len());
                self.document.objects.insert(idx, (*id, ann.clone()));
            }
            AppliedCommand::Moved { id, dx, dy } => {
                let _ = self.document.translate(*id, -*dx, -*dy);
            }
        }
        self.redo_stack.push(cmd);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        match &cmd {
            AppliedCommand::Added { id, ann } => {
                self.document.objects.push((*id, ann.clone()));
            }
            AppliedCommand::Removed { id, .. } => {
                let _ = self.document.remove(*id);
            }
            AppliedCommand::Moved { id, dx, dy } => {
                let _ = self.document.translate(*id, *dx, *dy);
            }
        }
        self.undo_stack.push(cmd);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> RgbaImage {
        let (w, h) = (64, 48);
        RgbaImage::new(w, h, [10, 20, 30, 255].repeat((w * h) as usize)).unwrap()
    }

    fn px(img: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        [
            img.data[i],
            img.data[i + 1],
            img.data[i + 2],
            img.data[i + 3],
        ]
    }

    fn count_matching(img: &RgbaImage, pred: impl Fn([u8; 4]) -> bool) -> usize {
        (0..img.height)
            .flat_map(|y| (0..img.width).map(move |x| (x, y)))
            .filter(|&(x, y)| pred(px(img, x, y)))
            .count()
    }

    #[test]
    fn hex_color_roundtrip() {
        let c = RgbaColor::new(0x12, 0xab, 0xff, 255);
        assert_eq!(c.to_hex(), "#12abff");
        assert_eq!(RgbaColor::from_hex("#12abff"), Some(c));
        assert_eq!(RgbaColor::from_hex("12abff80").map(|x| x.a), Some(0x80));
        assert_eq!(RgbaColor::from_hex("#xyz"), None);
    }

    #[test]
    fn blank_document_renders_base_unchanged() {
        let doc = Document::new(base()).unwrap();
        assert_eq!(doc.render_to_rgba().unwrap(), base());
    }

    #[test]
    fn rect_stroke_paints_border() {
        let mut doc = Document::new(base()).unwrap();
        doc.add(Annotation::Rect {
            x: 8.0,
            y: 8.0,
            w: 20.0,
            h: 12.0,
            stroke: RgbaColor::RED,
            fill: None,
            width: 3.0,
        });
        let img = doc.render_to_rgba().unwrap();
        let p = px(&img, 18, 8);
        assert!(
            p[0] > 200 && p[1] < 80,
            "top border pixel {p:?} should be red-ish"
        );
        assert_eq!(px(&img, 18, 14), [10, 20, 30, 255], "interior unchanged");
    }

    #[test]
    fn arrow_paints_pixels() {
        let mut doc = Document::new(base()).unwrap();
        doc.add(Annotation::Arrow {
            from: (5.0, 40.0),
            to: (50.0, 10.0),
            color: RgbaColor::RED,
            width: 3.0,
        });
        let img = doc.render_to_rgba().unwrap();
        assert!(count_matching(&img, |p| p[0] > 200 && p[1] < 100) > 20);
    }

    #[test]
    fn highlight_tints_but_keeps_base_visible() {
        let mut doc = Document::new(base()).unwrap();
        doc.add(Annotation::Highlight {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 10.0,
            color: RgbaColor::HIGHLIGHT,
        });
        let img = doc.render_to_rgba().unwrap();
        let p = px(&img, 20, 15);
        assert!(
            p[0] > 60 && p[1] > 60,
            "highlight pixel {p:?} should be tinted"
        );
        assert_eq!(px(&img, 40, 15), [10, 20, 30, 255]);
    }

    #[test]
    fn text_and_freehand_paint() {
        let mut doc = Document::new(base()).unwrap();
        doc.add(Annotation::Text {
            pos: (4.0, 30.0),
            text: "Hi".into(),
            font_family: "Sans".into(),
            font_size: 20.0,
            color: RgbaColor::WHITE,
        });
        doc.add(Annotation::Freehand {
            points: vec![(5.0, 5.0), (30.0, 5.0), (30.0, 20.0)],
            color: RgbaColor::RED,
            width: 3.0,
        });
        let img = doc.render_to_rgba().unwrap();
        assert!(
            count_matching(&img, |p| p[0] > 200 && p[1] > 200 && p[2] > 200) > 5,
            "white text"
        );
        assert!(
            count_matching(&img, |p| p[0] > 200 && p[1] < 100) > 10,
            "red freehand"
        );
    }

    #[test]
    fn history_add_move_undo_redo() {
        let mut hist = History::new(Document::new(base()).unwrap());
        let id = hist.add(Annotation::Rect {
            x: 8.0,
            y: 8.0,
            w: 10.0,
            h: 10.0,
            stroke: RgbaColor::RED,
            fill: None,
            width: 2.0,
        });
        assert_eq!(hist.document().objects().len(), 1);
        hist.translate_by(id, 5.0, 0.0).unwrap();
        assert_eq!(hist.document().get(id).unwrap().bounds().0, 12.0); // 8 - pad(1) + 5
        assert!(hist.undo()); // undo move
        assert!(hist.redo()); // redo move
        assert_eq!(hist.document().get(id).unwrap().bounds().0, 12.0);
        assert!(hist.undo()); // undo move again
        assert!(hist.undo()); // undo add
        assert!(hist.document().objects().is_empty());
        assert!(hist.redo()); // redo add restores the object
        assert_eq!(hist.document().objects().len(), 1);
        // Live-drag pattern: mutate directly, then record for undo.
        hist.document_mut().translate(id, 2.0, 0.0).unwrap();
        assert!(hist.record_move(id, 2.0, 0.0));
        assert_eq!(hist.document().get(id).unwrap().bounds().0, 9.0);
        assert!(hist.undo()); // undo the recorded live move
        assert_eq!(hist.document().get(id).unwrap().bounds().0, 7.0);
        assert!(hist.undo());
        assert!(!hist.undo());
        assert!(!hist.remove(u64::MAX));
    }

    #[test]
    fn export_png_writes_magic_bytes() {
        let mut doc = Document::new(base()).unwrap();
        doc.add(Annotation::Line {
            from: (2.0, 2.0),
            to: (40.0, 40.0),
            color: RgbaColor::GREEN,
            width: 2.0,
        });
        let path = std::env::temp_dir().join("printshot-editor-test.png");
        doc.export_png(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"\x89PNG");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn translate_shifts_all_variants() {
        let mut a = Annotation::Freehand {
            points: vec![(0.0, 0.0), (10.0, 5.0)],
            color: RgbaColor::RED,
            width: 2.0,
        };
        a.translate(3.0, -1.0);
        assert_eq!(a.bounds(), (2.0, -2.0, 12.0, 7.0));
    }
}
