// SPDX-License-Identifier: GPL-3.0-or-later
//! PrintShot — screenshot + annotation tool (Linux X11/Wayland).
//!
//! Phase 0: capture spikes only (`full`, `probe`, minimal `gui` overlay
//! behind the `gui` feature). The annotation editor is Phase 1.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use printshot_capture::{capture_blocking, BackendKind, SessionKind};
use printshot_core::config::PrintShotConfig;
use printshot_core::{CaptureRequest, ExportFormat, Frame};

#[derive(Debug, Parser)]
#[command(
    name = "printshot",
    version,
    about = "Screenshot + annotation for X11/Wayland"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Capture the full screen and save (or emit to stdout with --raw).
    Full(FullArgs),
    /// Report detected session/backends and capture one frame as a smoke test.
    Probe(ProbeArgs),
    /// Capture, then show the frozen frame fullscreen (overlay spike; Esc/click exits).
    /// Requires a build with `--features gui` and libgtk-4-dev installed.
    Gui(FullArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BackendArg {
    Auto,
    X11,
    Portal,
}

impl From<BackendArg> for BackendKind {
    fn from(v: BackendArg) -> Self {
        match v {
            BackendArg::Auto => BackendKind::Auto,
            BackendArg::X11 => BackendKind::X11,
            BackendArg::Portal => BackendKind::Portal,
        }
    }
}

#[derive(Debug, clap::Args)]
struct FullArgs {
    /// Backend to use (default: auto-detect from the session).
    #[arg(long, value_enum, default_value_t = BackendArg::Auto)]
    backend: BackendArg,
    /// Output PNG path. Default: $XDG_PICTURES_DIR/Screenshots/printshot-<ts>.png
    #[arg(long)]
    out: Option<PathBuf>,
    /// Write PNG bytes to stdout instead of a file.
    #[arg(long)]
    raw: bool,
    /// Wait this many milliseconds before capturing.
    #[arg(long, default_value_t = 0)]
    delay_ms: u64,
    /// Post-capture pixel crop `X,Y,W,H` (spike helper; logical coords in Phase 1).
    #[arg(long)]
    crop: Option<String>,
}

#[derive(Debug, clap::Args)]
struct ProbeArgs {
    #[arg(long, value_enum, default_value_t = BackendArg::Auto)]
    backend: BackendArg,
    /// Also save the captured frame to this PNG path.
    #[arg(long)]
    out: Option<PathBuf>,
}

fn parse_crop(s: &str) -> Result<CaptureRequest, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("--crop expects X,Y,W,H, got '{s}'"));
    }
    let n: Result<Vec<u32>, _> = parts.iter().map(|p| p.trim().parse()).collect();
    let n = n.map_err(|e| format!("--crop: {e}"))?;
    Ok(CaptureRequest::RegionPixels {
        x: n[0],
        y: n[1],
        w: n[2],
        h: n[3],
    })
}

#[derive(Clone)]
struct SaveOpts {
    out: Option<PathBuf>,
    raw: bool,
    save_dir: Option<PathBuf>,
    format: ExportFormat,
}

impl SaveOpts {
    fn new(out: Option<PathBuf>, raw: bool, config: &PrintShotConfig) -> Self {
        // An explicit output extension wins over the configured format.
        let format = out
            .as_ref()
            .and_then(|p| ExportFormat::from_path(p))
            .unwrap_or(config.format);
        Self {
            out,
            raw,
            save_dir: config.save_dir.clone(),
            format,
        }
    }
}

fn default_out_path(save_dir: Option<&std::path::Path>, format: ExportFormat) -> PathBuf {
    let dir = match save_dir {
        Some(d) => d.to_path_buf(),
        None => {
            let base = std::env::var_os("XDG_PICTURES_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures")))
                .unwrap_or_else(|| PathBuf::from("."));
            base.join("Screenshots")
        }
    };
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    dir.join(format!("printshot-{secs}.{}", format.extension()))
}

fn capture(args: &FullArgs) -> Result<printshot_capture::CaptureOutcome, String> {
    if args.delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(args.delay_ms));
    }
    let request = match &args.crop {
        Some(c) => {
            // Backends capture Full internally in Phase 0 and crop after;
            // capture_blocking already applies RegionPixels via the backend.
            parse_crop(c)?
        }
        None => CaptureRequest::Full,
    };
    capture_blocking(request, args.backend.into()).map_err(|e| e.to_string())
}

fn save_or_stdout(frame: &Frame, opts: &SaveOpts) -> Result<PathBuf, String> {
    if opts.raw {
        let bytes = frame.image.encode(opts.format).map_err(|e| e.to_string())?;
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(&bytes)
            .map_err(|e| format!("write stdout: {e}"))?;
        stdout.flush().map_err(|e| format!("flush stdout: {e}"))?;
        return Ok(PathBuf::from("-"));
    }
    let path = opts
        .out
        .clone()
        .unwrap_or_else(|| default_out_path(opts.save_dir.as_deref(), opts.format));
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    frame
        .image
        .save_encoded(&path, opts.format)
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    Ok(path)
}

fn cmd_full(args: FullArgs, config: &PrintShotConfig) -> Result<(), String> {
    let outcome = capture(&args)?;
    let opts = SaveOpts::new(args.out.clone(), args.raw, config);
    let path = save_or_stdout(&outcome.frame, &opts)?;
    if !args.raw {
        eprintln!(
            "printshot: backend={} {}x{} in {}ms -> {}",
            outcome.backend,
            outcome.frame.image.width,
            outcome.frame.image.height,
            outcome.elapsed_ms,
            path.display()
        );
        for a in &outcome.attempts {
            eprintln!("printshot: earlier backend failed: {a}");
        }
    }
    Ok(())
}

fn cmd_probe(args: ProbeArgs) -> Result<(), String> {
    let session = SessionKind::detect();
    eprintln!("printshot-probe: session={}", session.as_str());
    eprintln!(
        "printshot-probe: XDG_SESSION_TYPE={:?} WAYLAND_DISPLAY={} DISPLAY={}",
        std::env::var("XDG_SESSION_TYPE").ok(),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var_os("DISPLAY").is_some()
    );
    let outcome = capture_blocking(CaptureRequest::Full, args.backend.into())
        .map_err(|e| format!("capture failed: {e}"))?;
    eprintln!(
        "printshot-probe: backend={} {}x{} outputs={} elapsed={}ms source={}",
        outcome.backend,
        outcome.frame.image.width,
        outcome.frame.image.height,
        outcome.frame.outputs.len(),
        outcome.elapsed_ms,
        outcome.frame.source
    );
    for o in &outcome.frame.outputs {
        eprintln!(
            "printshot-probe: output logical=({},{}) {}x{} scale={} image={}x{}",
            o.logical_x,
            o.logical_y,
            o.logical_width,
            o.logical_height,
            o.scale,
            o.image_width,
            o.image_height
        );
    }
    for a in &outcome.attempts {
        eprintln!("printshot-probe: failed attempt: {a}");
    }
    if let Some(path) = &args.out {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        outcome
            .frame
            .image
            .save_png(path)
            .map_err(|e| format!("save {}: {e}", path.display()))?;
        eprintln!("printshot-probe: saved {}", path.display());
    }
    Ok(())
}

#[cfg(feature = "gui")]
fn cmd_gui(args: FullArgs, config: &PrintShotConfig) -> Result<(), String> {
    run_overlay_capture(args, config)
}

#[cfg(not(feature = "gui"))]
fn cmd_gui(_args: FullArgs, _config: &PrintShotConfig) -> Result<(), String> {
    Err("gui overlay not compiled in. Build with `--features gui` (requires libgtk-4-dev + pkg-config). Phase 0 capture spikes: use `full`/`probe`.".into())
}

/// Monitor geometry from GDK for the enrichment of portal frames
/// (the portal returns a stitched image and no geometry).
#[cfg(feature = "gui")]
fn gdk_monitors(window: &gtk4::ApplicationWindow) -> Vec<printshot_core::MonitorGeometry> {
    use gtk4::prelude::*;
    let display = gtk4::prelude::WidgetExt::display(window);
    let monitors = display.monitors();
    let mut out = Vec::new();
    for i in 0..monitors.n_items() {
        let Some(obj) = monitors.item(i) else {
            continue;
        };
        let Ok(m) = obj.downcast::<gtk4::gdk::Monitor>() else {
            continue;
        };
        let g = m.geometry();
        out.push(printshot_core::MonitorGeometry {
            logical_x: g.x(),
            logical_y: g.y(),
            logical_width: g.width() as u32,
            logical_height: g.height() as u32,
            scale_factor: m.scale_factor() as f64,
        });
    }
    out
}

// ---- Selection windows (Sprint A) ----

#[cfg(feature = "gui")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

#[cfg(feature = "gui")]
#[allow(dead_code)] // `start` kept for symmetry with drag begin state
#[derive(Clone, Copy, Debug)]
enum Drag {
    New(f64, f64),
    Move {
        start: (f64, f64),
        orig: (f64, f64, f64, f64),
    },
    Resize {
        handle: Handle,
        start: (f64, f64),
        orig: (f64, f64, f64, f64),
    },
}

#[cfg(feature = "gui")]
struct SelState {
    surface: gtk4::cairo::ImageSurface,
    /// This output's crop of the stitched frame (editor base image).
    output_image: std::rc::Rc<printshot_core::RgbaImage>,
    info: printshot_core::OutputInfo,
    selection: Option<(f64, f64, f64, f64)>,
    drag: Option<Drag>,
    /// True once Enter opened the editor in this window; the selection
    /// key handler then stands down (editor has its own shortcuts).
    editing: bool,
}

#[cfg(feature = "gui")]
fn handle_points(sel: (f64, f64, f64, f64)) -> [(Handle, f64, f64); 8] {
    let (x, y, w, h) = sel;
    let (r, b) = (x + w, y + h);
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    [
        (Handle::NW, x, y),
        (Handle::N, cx, y),
        (Handle::NE, r, y),
        (Handle::E, r, cy),
        (Handle::SE, r, b),
        (Handle::S, cx, b),
        (Handle::SW, x, b),
        (Handle::W, x, cy),
    ]
}

#[cfg(feature = "gui")]
fn hit_handle(sel: (f64, f64, f64, f64), x: f64, y: f64, tol: f64) -> Option<Handle> {
    for (h, hx, hy) in handle_points(sel) {
        if (x - hx).abs() <= tol && (y - hy).abs() <= tol {
            return Some(h);
        }
    }
    None
}

#[cfg(feature = "gui")]
fn rect_from_points(x0: f64, y0: f64, x1: f64, y1: f64, lw: f64, lh: f64) -> (f64, f64, f64, f64) {
    let x = x0.min(x1).clamp(0.0, lw);
    let y = y0.min(y1).clamp(0.0, lh);
    let r = x0.max(x1).clamp(0.0, lw);
    let b = y0.max(y1).clamp(0.0, lh);
    (x, y, (r - x).max(0.0), (b - y).max(0.0))
}

#[cfg(feature = "gui")]
fn draw_selection(ctx: &gtk4::cairo::Context, st: &SelState, alloc_w: f64, alloc_h: f64) {
    let lw = st.info.logical_width as f64;
    let lh = st.info.logical_height as f64;
    if lw <= 0.0 || lh <= 0.0 || alloc_w <= 0.0 || alloc_h <= 0.0 {
        return;
    }
    ctx.scale(alloc_w / lw, alloc_h / lh);
    let _ = ctx.set_source_surface(&st.surface, 0.0, 0.0);
    let _ = ctx.paint();
    ctx.select_font_face(
        "Sans",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    if let Some((x, y, w, h)) = st.selection {
        // Dim everything outside the selection, then repaint inside.
        ctx.set_source_rgba(0.0, 0.0, 0.0, 0.55);
        let _ = ctx.paint();
        let _ = ctx.save();
        ctx.rectangle(x, y, w, h);
        ctx.clip();
        let _ = ctx.set_source_surface(&st.surface, 0.0, 0.0);
        let _ = ctx.paint();
        let _ = ctx.restore();
        // Border.
        ctx.set_line_width(2.0);
        ctx.set_source_rgb(1.0, 1.0, 1.0);
        ctx.rectangle(x, y, w, h);
        let _ = ctx.stroke();
        // Handles.
        for (_, hx, hy) in handle_points((x, y, w, h)) {
            let s = 6.0;
            ctx.rectangle(hx - s / 2.0, hy - s / 2.0, s, s);
            ctx.set_source_rgb(1.0, 1.0, 1.0);
            let _ = ctx.fill();
            ctx.set_source_rgb(0.0, 0.0, 0.0);
            ctx.rectangle(hx - s / 2.0, hy - s / 2.0, s, s);
            let _ = ctx.stroke();
        }
        // Size label (logical pixels), above the selection when possible.
        let text = format!("{}×{}", w.round() as i32, h.round() as i32);
        ctx.set_font_size(16.0);
        let ly = if y > 24.0 { y - 8.0 } else { y + 20.0 };
        ctx.move_to(x + 1.0, ly + 1.0);
        ctx.set_source_rgba(0.0, 0.0, 0.0, 0.85);
        let _ = ctx.show_text(&text);
        ctx.move_to(x, ly);
        ctx.set_source_rgb(1.0, 1.0, 1.0);
        let _ = ctx.show_text(&text);
    } else {
        let text = "Arraste para selecionar • Solte para editar • Esc: cancelar";
        ctx.set_font_size(20.0);
        if let Ok(ext) = ctx.text_extents(text) {
            let tx = ((lw - ext.width()) / 2.0).max(0.0);
            let ty = lh / 2.0;
            ctx.move_to(tx + 1.0, ty + 1.0);
            ctx.set_source_rgba(0.0, 0.0, 0.0, 0.85);
            let _ = ctx.show_text(text);
            ctx.move_to(tx, ty);
            ctx.set_source_rgb(1.0, 1.0, 1.0);
            let _ = ctx.show_text(text);
        }
    }
}

// ---- Annotation editor (Sprint B UI) ----

#[cfg(feature = "gui")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Select,
    Arrow,
    Rect,
    Line,
    Highlight,
    Freehand,
    Text,
}

#[cfg(feature = "gui")]
#[allow(dead_code)] // `current`/`start` retained as drag-session state
#[derive(Clone, Copy, Debug)]
enum EditorDrag {
    Shape {
        start: (f64, f64),
        current: (f64, f64),
    },
    FreehandDraw {
        start: (f64, f64),
    },
    MoveObj {
        id: printshot_core::editor::ObjectId,
        start: (f64, f64),
        last_delta: (f64, f64),
        total_delta: (f64, f64),
    },
    TextPending {
        start: (f64, f64),
    },
    /// Selection manipulation inside the editor (logical coords).
    ResizeSel {
        handle: Handle,
        orig: (f64, f64, f64, f64),
    },
    MoveSel {
        orig: (f64, f64, f64, f64),
    },
    NewSel {
        start: (f64, f64),
    },
}

#[cfg(feature = "gui")]
struct EditorState {
    history: printshot_core::editor::History,
    info: printshot_core::OutputInfo,
    /// Selection in output-logical coordinates; still editable in the
    /// editor (handles always grabbable, Select tool moves/resizes).
    /// Export crops the rendered output to this selection.
    selection: Option<(f64, f64, f64, f64)>,
    tool: Tool,
    color: printshot_core::editor::RgbaColor,
    width: f64,
    fill: bool,
    preview: Option<printshot_core::editor::Annotation>,
    drag: Option<EditorDrag>,
    text_pos: Option<(f64, f64)>,
}

/// Render the document and crop to the current selection (if any).
#[cfg(feature = "gui")]
fn editor_render_cropped(st: &EditorState) -> Result<printshot_core::RgbaImage, String> {
    let img = st
        .history
        .document()
        .render_to_rgba()
        .map_err(|e| e.to_string())?;
    let frame = Frame {
        image: img,
        outputs: Vec::new(),
        source: "editor".into(),
    };
    let frame = if let Some(sel) = st.selection {
        let (lx, ly, lw, lh) = (
            sel.0.round().max(0.0) as u32,
            sel.1.round().max(0.0) as u32,
            sel.2.round().max(0.0) as u32,
            sel.3.round().max(0.0) as u32,
        );
        if lw == 0 || lh == 0 {
            return Err("empty selection".into());
        }
        let (x, y, w, h) = st.info.frame_pixel_rect(lx, ly, lw, lh);
        // frame_pixel_rect is in stitched-frame coords; the rendered
        // document is this output only, so subtract the output offset.
        let (x, y) = (x - st.info.image_x, y - st.info.image_y);
        frame
            .crop_pixels(x, y, w, h)
            .map_err(|e| format!("crop {x},{y} {w}x{h}: {e}"))?
    } else {
        frame
    };
    Ok(frame.image)
}

/// Save the annotated crop. Inside Flatpak (no explicit `--out`), the
/// FileChooser portal is used — direct host-path writes do not persist
/// reliably through the sandbox (Phase 0 finding). Native builds write
/// directly (config save_dir / default Pictures path).
#[cfg(feature = "gui")]
async fn editor_save_async(
    img: &printshot_core::RgbaImage,
    opts: &SaveOpts,
) -> Result<PathBuf, String> {
    let in_flatpak = std::env::var_os("FLATPAK_ID").is_some();
    if in_flatpak && opts.out.is_none() && !opts.raw {
        let name = default_out_path(None, opts.format)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("printshot.{}", opts.format.extension()));
        let request = printshot_capture::FileChooser::save_file()
            .title(Some("Salvar captura"))
            .current_name(Some(name.as_str()))
            .modal(Some(false))
            .send()
            .await
            .map_err(|e| format!("save portal send: {e}"))?;
        let response = request
            .response()
            .map_err(|e| format!("save portal response: {e}"))?;
        let uri = response
            .uris()
            .first()
            .map(|u| u.as_str().to_string())
            .ok_or_else(|| "save portal returned no URI".to_string())?;
        let path = printshot_capture::file_uri_to_path(&uri)
            .ok_or_else(|| format!("save portal returned non-file URI: {uri}"))?;
        img.save_encoded(&path, opts.format)
            .map_err(|e| format!("save {}: {e}", path.display()))?;
        return Ok(path);
    }
    let frame = Frame {
        image: img.clone(),
        outputs: Vec::new(),
        source: "editor".into(),
    };
    save_or_stdout(&frame, opts)
}

/// Copy the annotated crop to the clipboard and keep the process alive
/// (resident) so clipboard ownership survives the editor windows:
/// holds the application, then closes all windows. The GDK clipboard
/// keeps the texture alive with the process; a later launch (single
/// instance) reactivates the app, and Esc/quit exits it.
#[cfg(feature = "gui")]
fn editor_copy_and_reside(st: &EditorState, app: &gtk4::Application) -> Result<(), String> {
    use gtk4::prelude::*;
    let img = editor_render_cropped(st)?;
    let texture = gtk4::gdk::MemoryTexture::new(
        img.width as i32,
        img.height as i32,
        gtk4::gdk::MemoryFormat::R8g8b8a8,
        &gtk4::glib::Bytes::from(&img.data[..]),
        img.width as usize * 4,
    );
    let display = gtk4::gdk::Display::default().ok_or("no GDK display")?;
    display.clipboard().set_texture(&texture);
    // gtk4-rs `hold()` returns a guard that releases on drop; forget it
    // so the process stays resident holding clipboard ownership until
    // an explicit quit (new activation reuses this instance).
    std::mem::forget(app.hold());
    for w in app.windows() {
        w.close();
    }
    eprintln!(
        "printshot: editor copied {}x{} to clipboard (resident)",
        img.width, img.height
    );
    Ok(())
}

#[cfg(feature = "gui")]
fn tool_name(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "select",
        Tool::Arrow => "arrow",
        Tool::Rect => "rect",
        Tool::Line => "line",
        Tool::Highlight => "highlight",
        Tool::Freehand => "freehand",
        Tool::Text => "text",
    }
}

#[cfg(feature = "gui")]
fn tool_from_name(name: &str) -> Option<Tool> {
    Some(match name {
        "select" => Tool::Select,
        "arrow" => Tool::Arrow,
        "rect" => Tool::Rect,
        "line" => Tool::Line,
        "highlight" => Tool::Highlight,
        "freehand" => Tool::Freehand,
        "text" => Tool::Text,
        _ => return None,
    })
}

#[cfg(feature = "gui")]
fn persist_config(config: &PrintShotConfig, st: &EditorState) {
    let mut cfg = config.clone();
    cfg.last_tool = Some(tool_name(st.tool).to_string());
    cfg.last_color = Some(st.color.to_hex());
    if let Err(e) = cfg.save() {
        eprintln!("printshot: config save failed: {e}");
    }
}

#[cfg(feature = "gui")]
#[allow(clippy::too_many_arguments)]
fn make_shape(
    tool: Tool,
    color: printshot_core::editor::RgbaColor,
    width: f64,
    fill: bool,
    start: (f64, f64),
    current: (f64, f64),
    lw: f64,
    lh: f64,
) -> Option<printshot_core::editor::Annotation> {
    use printshot_core::editor::Annotation::*;
    match tool {
        Tool::Arrow => Some(Arrow {
            from: start,
            to: current,
            color,
            width,
        }),
        Tool::Line => Some(Line {
            from: start,
            to: current,
            color,
            width,
        }),
        Tool::Rect => {
            let (x, y, w, h) = rect_from_points(start.0, start.1, current.0, current.1, lw, lh);
            Some(Rect {
                x,
                y,
                w,
                h,
                stroke: color,
                fill: fill.then_some(printshot_core::editor::RgbaColor::new(
                    color.r, color.g, color.b, 170,
                )),
                width,
            })
        }
        Tool::Highlight => {
            let (x, y, w, h) = rect_from_points(start.0, start.1, current.0, current.1, lw, lh);
            Some(Highlight {
                x,
                y,
                w,
                h,
                color: printshot_core::editor::RgbaColor::new(color.r, color.g, color.b, 90),
            })
        }
        _ => None,
    }
}

/// Replace the selection window's content with the annotation editor
/// over the full output image: the selection stays as an editable
/// overlay (handles/move/new selection), annotations are drawn in
/// output-image pixels, and saving crops the rendered output to the
/// current selection. Toolbar is a top overlay card.
#[cfg(feature = "gui")]
#[allow(clippy::too_many_arguments)]
fn show_editor(
    app: &gtk4::Application,
    window: &gtk4::ApplicationWindow,
    output: &printshot_core::RgbaImage,
    info: &printshot_core::OutputInfo,
    sel: (f64, f64, f64, f64),
    out: Option<PathBuf>,
    raw: bool,
    error_cell: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    config: PrintShotConfig,
) {
    use gtk4::prelude::*;
    use printshot_core::editor::{Annotation, Document, History, RgbaColor};

    let document = match Document::new(output.clone()) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("printshot: editor init failed: {e}");
            *error_cell.lock().unwrap() = Some(e.to_string());
            app.quit();
            return;
        }
    };

    let initial_tool = config
        .last_tool
        .as_deref()
        .and_then(tool_from_name)
        .unwrap_or(Tool::Arrow);
    let initial_color = config
        .last_color
        .as_deref()
        .and_then(RgbaColor::from_hex)
        .unwrap_or(RgbaColor::RED);
    let state = std::rc::Rc::new(std::cell::RefCell::new(EditorState {
        history: History::new(document),
        info: *info,
        selection: Some(sel),
        tool: initial_tool,
        color: initial_color,
        width: 3.0,
        fill: false,
        preview: None,
        drag: None,
        text_pos: None,
    }));

    let area = gtk4::DrawingArea::new();
    // Toolbar widget (created below); its allocation tells the draw
    // func which rectangle to frost-blur behind the card.
    let toolbar_ref: std::rc::Rc<std::cell::RefCell<Option<gtk4::Box>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let st_draw = state.clone();
    let toolbar_draw = toolbar_ref.clone();
    area.set_draw_func(move |_a, ctx, w, h| {
        let st = st_draw.borrow();
        let base = st.history.document().base();
        let (bw, bh) = (base.width as f64, base.height as f64);
        if bw <= 0.0 || bh <= 0.0 || w <= 0 || h <= 0 {
            return;
        }
        ctx.scale(w as f64 / bw, h as f64 / bh);
        st.history.document().render(ctx);
        if let Some(p) = &st.preview {
            printshot_core::editor::render_annotation(ctx, p);
        }
        // Editable selection overlay (logical coords -> image px here,
        // since ctx is currently scaled into image-pixel space).
        if let Some(sel) = st.selection {
            let (lw, lh) = (st.info.logical_width as f64, st.info.logical_height as f64);
            if lw > 0.0 && lh > 0.0 {
                let (ix, iy, iw, ih) = (
                    sel.0 * bw / lw,
                    sel.1 * bh / lh,
                    sel.2 * bw / lw,
                    sel.3 * bh / lh,
                );
                let _ = ctx.save();
                ctx.rectangle(0.0, 0.0, bw, bh);
                ctx.rectangle(ix, iy, iw, ih);
                ctx.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
                ctx.set_source_rgba(0.0, 0.0, 0.0, 0.45);
                let _ = ctx.fill();
                let _ = ctx.restore();
                let line_w = 2.0 * bw / w as f64;
                ctx.set_line_width(line_w);
                ctx.set_source_rgb(1.0, 1.0, 1.0);
                ctx.rectangle(ix, iy, iw, ih);
                let _ = ctx.stroke();
                let hs = 10.0 * bw / w as f64;
                for (_, hx, hy) in handle_points(sel) {
                    let (px, py) = (hx * bw / lw, hy * bh / lh);
                    ctx.rectangle(px - hs / 2.0, py - hs / 2.0, hs, hs);
                    ctx.set_source_rgb(1.0, 1.0, 1.0);
                    let _ = ctx.fill();
                    ctx.set_source_rgb(0.0, 0.0, 0.0);
                    ctx.rectangle(px - hs / 2.0, py - hs / 2.0, hs, hs);
                    let _ = ctx.stroke();
                }
            }
        }
        // Frosted backdrop behind the toolbar card: downscale the
        // rendered document region behind the toolbar and paint it
        // back upscaled (bilinear) — a cheap box/Gaussian-style blur.
        // The card's translucent CSS background then composites over
        // it. (GTK has no compositor backdrop blur to rely on.)
        let trect = toolbar_draw
            .borrow()
            .as_ref()
            .map(|tb| tb.allocation())
            .filter(|a| a.width() > 0 && a.height() > 0);
        let (tx, ty, tw, th) = match trect {
            Some(a) => (
                a.x() as f64,
                a.y() as f64,
                a.width() as f64,
                a.height() as f64,
            ),
            None => (w as f64 * 0.1, 10.0, w as f64 * 0.8, 68.0),
        };
        let (rx, ry, rw, rh) = (
            tx * bw / w as f64,
            ty * bh / h as f64,
            tw * bw / w as f64,
            th * bh / h as f64,
        );
        let sd = 0.18;
        let temp_w = ((rw * sd) as i32).max(1);
        let temp_h = ((rh * sd) as i32).max(1);
        if let Ok(temp) =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, temp_w, temp_h)
        {
            if let Ok(tctx) = gtk4::cairo::Context::new(&temp) {
                tctx.scale(sd, sd);
                tctx.translate(-rx, -ry);
                st.history.document().render(&tctx);
                let _ = ctx.save();
                ctx.rectangle(rx, ry, rw, rh);
                ctx.clip();
                ctx.translate(rx, ry);
                ctx.scale(1.0 / sd, 1.0 / sd);
                let _ = ctx.set_source_surface(&temp, 0.0, 0.0);
                let _ = ctx.paint();
                let _ = ctx.restore();
            }
        }
    });

    // Text entry popover (anchored at the click point).
    let popover = gtk4::Popover::new();
    let pop_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let entry = gtk4::Entry::new();
    entry.set_placeholder_text(Some("Texto da anotação"));
    let size_spin = gtk4::SpinButton::new(
        Some(&gtk4::Adjustment::new(28.0, 8.0, 96.0, 1.0, 4.0, 4.0)),
        0.0,
        0,
    );
    size_spin.set_tooltip_text(Some("Tamanho da fonte"));
    pop_box.append(&entry);
    pop_box.append(&size_spin);
    popover.set_child(Some(&pop_box));
    popover.set_parent(&area);
    {
        let st_t = state.clone();
        let pop_t = popover.clone();
        let area_t = area.clone();
        let spin_t = size_spin.clone();
        entry.connect_activate(move |entry| {
            let text = entry.text().to_string();
            if !text.trim().is_empty() {
                let (pos, color) = {
                    let st = st_t.borrow();
                    (st.text_pos.unwrap_or((0.0, 0.0)), st.color)
                };
                st_t.borrow_mut().history.add(Annotation::Text {
                    pos,
                    text,
                    font_family: "Sans".into(),
                    font_size: spin_t.value(),
                    color,
                });
                area_t.queue_draw();
            }
            entry.set_text("");
            pop_t.popdown();
        });
    }

    // --- Editor mouse gestures ---
    let drag = gtk4::GestureDrag::new();
    let st_b = state.clone();
    let area_b = area.clone();
    drag.connect_drag_begin(move |_g, x, y| {
        let mut st = st_b.borrow_mut();
        let base = st.history.document().base();
        let alloc = area_b.allocation();
        let (bw, bh) = (base.width as f64, base.height as f64);
        let img = (
            x * bw / alloc.width().max(1) as f64,
            y * bh / alloc.height().max(1) as f64,
        );
        // Selection handles always win, regardless of the active tool.
        let (lw, lh) = (st.info.logical_width as f64, st.info.logical_height as f64);
        let logical = (
            x * lw / alloc.width().max(1) as f64,
            y * lh / alloc.height().max(1) as f64,
        );
        if let Some(sel) = st.selection {
            let tol = 12.0 * lw / alloc.width().max(1) as f64;
            if let Some(handle) = hit_handle(sel, logical.0, logical.1, tol) {
                st.drag = Some(EditorDrag::ResizeSel { handle, orig: sel });
                return;
            }
        }
        match st.tool {
            Tool::Text => st.drag = Some(EditorDrag::TextPending { start: img }),
            Tool::Freehand => {
                let (color, width) = (st.color, st.width);
                st.drag = Some(EditorDrag::FreehandDraw { start: img });
                st.preview = Some(Annotation::Freehand {
                    points: vec![img],
                    color,
                    width,
                });
            }
            Tool::Select => {
                let mut found = None;
                for (id, ann) in st.history.document().objects().iter().rev() {
                    let (bx, by, bw2, bh2) = ann.bounds();
                    if img.0 >= bx && img.0 <= bx + bw2 && img.1 >= by && img.1 <= by + bh2 {
                        found = Some(*id);
                        break;
                    }
                }
                if let Some(id) = found {
                    st.drag = Some(EditorDrag::MoveObj {
                        id,
                        start: img,
                        last_delta: (0.0, 0.0),
                        total_delta: (0.0, 0.0),
                    });
                } else if st
                    .selection
                    .is_some_and(|sel| inside(sel, logical.0, logical.1))
                {
                    st.drag = Some(EditorDrag::MoveSel {
                        orig: st.selection.unwrap(),
                    });
                } else {
                    st.drag = Some(EditorDrag::NewSel { start: logical });
                    st.selection = Some((logical.0, logical.1, 0.0, 0.0));
                }
            }
            _ => {
                st.drag = Some(EditorDrag::Shape {
                    start: img,
                    current: img,
                })
            }
        }
    });
    let st_u = state.clone();
    let area_u = area.clone();
    drag.connect_drag_update(move |_g, dx, dy| {
        let mut st = st_u.borrow_mut();
        let base = st.history.document().base();
        let alloc = area_u.allocation();
        let (bw, bh) = (base.width as f64, base.height as f64);
        let (ddx, ddy) = (
            dx * bw / alloc.width().max(1) as f64,
            dy * bh / alloc.height().max(1) as f64,
        );
        let (lw, lh) = (st.info.logical_width as f64, st.info.logical_height as f64);
        let (ldx, ldy) = (
            dx * lw / alloc.width().max(1) as f64,
            dy * lh / alloc.height().max(1) as f64,
        );
        match st.drag {
            Some(EditorDrag::Shape { start, .. }) => {
                let cur = (start.0 + ddx, start.1 + ddy);
                st.drag = Some(EditorDrag::Shape {
                    start,
                    current: cur,
                });
                let (tool, color, width, fill) = (st.tool, st.color, st.width, st.fill);
                st.preview = make_shape(tool, color, width, fill, start, cur, bw, bh);
            }
            Some(EditorDrag::FreehandDraw { start }) => {
                let p = (start.0 + ddx, start.1 + ddy);
                if let Some(Annotation::Freehand { points, .. }) = &mut st.preview {
                    points.push(p);
                }
            }
            Some(EditorDrag::MoveObj { id, .. }) => {
                let prev = match st.drag {
                    Some(EditorDrag::MoveObj { last_delta, .. }) => last_delta,
                    _ => (0.0, 0.0),
                };
                let inc = (ddx - prev.0, ddy - prev.1);
                let _ = st.history.document_mut().translate(id, inc.0, inc.1);
                if let Some(EditorDrag::MoveObj {
                    last_delta,
                    total_delta,
                    ..
                }) = &mut st.drag
                {
                    *last_delta = (ddx, ddy);
                    *total_delta = (ddx, ddy);
                }
            }
            Some(EditorDrag::ResizeSel { handle, orig }) => {
                st.selection = Some(resize_rect(orig, handle, ldx, ldy, lw, lh));
            }
            Some(EditorDrag::MoveSel { orig }) => {
                let nx = (orig.0 + ldx).clamp(0.0, (lw - orig.2).max(0.0));
                let ny = (orig.1 + ldy).clamp(0.0, (lh - orig.3).max(0.0));
                st.selection = Some((nx, ny, orig.2, orig.3));
            }
            Some(EditorDrag::NewSel { start }) => {
                st.selection = Some(rect_from_points(
                    start.0,
                    start.1,
                    start.0 + ldx,
                    start.1 + ldy,
                    lw,
                    lh,
                ));
            }
            _ => {}
        }
        area_u.queue_draw();
    });
    let st_e = state.clone();
    let area_e = area.clone();
    let pop_e = popover.clone();
    drag.connect_drag_end(move |_g, x, y| {
        let mut st = st_e.borrow_mut();
        match st.drag.take() {
            Some(EditorDrag::Shape { .. }) => {
                if st.tool != Tool::Text {
                    if let Some(ann) = st.preview.take() {
                        let ok = match &ann {
                            Annotation::Rect { w, h, .. } | Annotation::Highlight { w, h, .. } => {
                                *w >= 2.0 && *h >= 2.0
                            }
                            Annotation::Arrow { from, to, .. }
                            | Annotation::Line { from, to, .. } => {
                                ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt() >= 4.0
                            }
                            _ => true,
                        };
                        if ok {
                            st.history.add(ann);
                        }
                    }
                } else {
                    st.preview = None;
                }
            }
            Some(EditorDrag::FreehandDraw { .. }) => {
                if let Some(ann) = st.preview.take() {
                    if let Annotation::Freehand { points, .. } = &ann {
                        if points.len() >= 2 {
                            st.history.add(ann);
                        }
                    }
                }
            }
            Some(EditorDrag::MoveObj {
                id, total_delta, ..
            }) => {
                st.history.record_move(id, total_delta.0, total_delta.1);
            }
            Some(EditorDrag::ResizeSel { .. }) | Some(EditorDrag::MoveSel { .. }) => {
                // Selection already mutated live during update.
            }
            Some(EditorDrag::NewSel { .. }) => {
                if let Some((_, _, w, h)) = st.selection {
                    if w < 2.0 || h < 2.0 {
                        st.selection = None;
                    }
                }
            }
            Some(EditorDrag::TextPending { start }) => {
                st.text_pos = Some(start);
                drop(st);
                pop_e.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                pop_e.popup();
                return;
            }
            None => {}
        }
        area_e.queue_draw();
    });
    area.add_controller(drag);

    // --- Toolbar overlay ---
    let css = gtk4::CssProvider::new();
    css.load_from_data(
        ".toolbar-card { background: rgba(28,28,32,0.66); backdrop-filter: blur(14px) saturate(160%); border-radius: 14px; padding: 6px; \
         border: 1px solid rgba(255,255,255,0.14); box-shadow: 0 6px 24px rgba(0,0,0,0.45); } \
         .toolbar-card button { border-radius: 9px; padding: 5px 9px; color: #f2f2f2; \
         background: transparent; border: none; } \
         .toolbar-card button:hover { background: rgba(255,255,255,0.12); } \
         .toolbar-card button:checked { background: #3584e4; color: #ffffff; } \
         .toolbar-card button.palette-btn { padding: 3px; border-radius: 999px; } \
         .toolbar-card button.palette-btn.selected { box-shadow: inset 0 0 0 2px #ffffff; } \
         .toolbar-card button.save-btn { background: #3584e4; color: #ffffff; font-weight: bold; } \
         .toolbar-card button.save-btn:hover { background: #4a90e8; } \
         .toolbar-card checkbutton { color: #f2f2f2; } \
         .toolbar-card separator { background: rgba(255,255,255,0.18); margin: 4px 2px; }",
    );
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::WidgetExt::display(window),
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    toolbar.add_css_class("toolbar-card");
    toolbar.set_halign(gtk4::Align::Center);
    toolbar.set_valign(gtk4::Align::Start);
    toolbar.set_margin_top(10);
    toolbar.set_margin_start(8);
    toolbar.set_margin_end(8);
    *toolbar_ref.borrow_mut() = Some(toolbar.clone());

    let mut first_toggle: Option<gtk4::ToggleButton> = None;
    for (tool, label, tip) in [
        (Tool::Select, "Selecionar", "Mover objetos existentes"),
        (Tool::Arrow, "Seta", "Desenhar uma seta"),
        (
            Tool::Rect,
            "Retângulo",
            "Desenhar um retângulo (bordas + preenchimento opcional)",
        ),
        (Tool::Line, "Linha", "Desenhar uma linha reta"),
        (
            Tool::Highlight,
            "Marca-texto",
            "Destacar uma área com cor translúcida",
        ),
        (Tool::Freehand, "Desenhar", "Desenho à mão livre"),
        (Tool::Text, "Texto", "Inserir texto livre"),
    ] {
        let b = gtk4::ToggleButton::with_label(label);
        b.set_tooltip_text(Some(tip));
        match &first_toggle {
            Some(first) => {
                b.set_group(Some(first));
                if tool == initial_tool {
                    b.set_active(true);
                }
            }
            None => {
                first_toggle = Some(b.clone());
                if tool == initial_tool {
                    b.set_active(true);
                }
            }
        }
        let st_t = state.clone();
        b.connect_toggled(move |btn| {
            if btn.is_active() {
                st_t.borrow_mut().tool = tool;
            }
        });
        toolbar.append(&b);
    }

    toolbar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
    let palette_colors = [
        RgbaColor::RED,
        RgbaColor::new(255, 128, 0, 255),
        RgbaColor::YELLOW,
        RgbaColor::GREEN,
        RgbaColor::BLUE,
        RgbaColor::WHITE,
        RgbaColor::BLACK,
    ];
    let mut palette_btns: Vec<gtk4::Button> = Vec::new();
    for (idx, c) in palette_colors.iter().enumerate() {
        let b = gtk4::Button::new();
        b.add_css_class("palette-btn");
        if idx == 0 {
            b.add_css_class("selected");
        }
        let lab = gtk4::Label::new(None);
        lab.set_markup(&format!(
            "<span size='x-large' foreground='#{:02x}{:02x}{:02x}'>●</span>",
            c.r, c.g, c.b
        ));
        b.set_child(Some(&lab));
        palette_btns.push(b);
    }
    for (b, c) in palette_btns.iter().zip(palette_colors.iter()) {
        let st_c = state.clone();
        let all = palette_btns.clone();
        let this = b.clone();
        let col = *c;
        b.connect_clicked(move |_| {
            st_c.borrow_mut().color = col;
            for pb in &all {
                pb.remove_css_class("selected");
            }
            this.add_css_class("selected");
        });
        toolbar.append(b);
    }

    let color_btn = gtk4::ColorButton::with_rgba(&gtk4::gdk::RGBA::new(1.0, 0.0, 0.0, 1.0));
    color_btn.set_tooltip_text(Some("Cor personalizada"));
    let st_cb = state.clone();
    let palette_clear = palette_btns.clone();
    color_btn.connect_color_set(move |btn| {
        let rgba = btn.rgba();
        st_cb.borrow_mut().color = RgbaColor::new(
            (rgba.red() * 255.0).round() as u8,
            (rgba.green() * 255.0).round() as u8,
            (rgba.blue() * 255.0).round() as u8,
            (rgba.alpha() * 255.0).round() as u8,
        );
        for pb in &palette_clear {
            pb.remove_css_class("selected");
        }
    });
    toolbar.append(&color_btn);
    toolbar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));

    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 1.0, 20.0, 1.0);
    scale.set_tooltip_text(Some("Espessura do traço"));
    scale.set_value(3.0);
    scale.set_size_request(120, -1);
    let st_w = state.clone();
    scale.connect_value_changed(move |s| {
        st_w.borrow_mut().width = s.value();
    });
    toolbar.append(&scale);

    let fill_btn = gtk4::CheckButton::with_label("Preenchimento");
    fill_btn.set_tooltip_text(Some("Preencher retângulos com a cor selecionada"));
    let st_f = state.clone();
    fill_btn.connect_toggled(move |btn| {
        st_f.borrow_mut().fill = btn.is_active();
    });
    toolbar.append(&fill_btn);

    toolbar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
    let undo_btn = gtk4::Button::with_label("Desfazer");
    undo_btn.set_tooltip_text(Some("Desfazer (Ctrl+Z)"));
    let st_undo = state.clone();
    let area_u2 = area.clone();
    undo_btn.connect_clicked(move |_| {
        st_undo.borrow_mut().history.undo();
        area_u2.queue_draw();
    });
    toolbar.append(&undo_btn);
    let redo_btn = gtk4::Button::with_label("Refazer");
    redo_btn.set_tooltip_text(Some("Refazer (Ctrl+Shift+Z)"));
    let st_redo = state.clone();
    let area_r = area.clone();
    redo_btn.connect_clicked(move |_| {
        st_redo.borrow_mut().history.redo();
        area_r.queue_draw();
    });
    toolbar.append(&redo_btn);

    let copy_btn = gtk4::Button::with_label("Copiar");
    copy_btn.set_tooltip_text(Some("Copiar para a área de transferência (Ctrl+C)"));
    let st_c2 = state.clone();
    let app_c2 = app.clone();
    let err_c2 = error_cell.clone();
    let cfg_c = config.clone();
    copy_btn.connect_clicked(move |_| {
        persist_config(&cfg_c, &st_c2.borrow());
        if let Err(e) = editor_copy_and_reside(&st_c2.borrow(), &app_c2) {
            eprintln!("printshot: editor copy failed: {e}");
            *err_c2.lock().unwrap() = Some(e);
            app_c2.quit();
        }
    });
    toolbar.append(&copy_btn);

    let save_btn = gtk4::Button::with_label("Salvar");
    save_btn.add_css_class("save-btn");
    save_btn.set_tooltip_text(Some("Salvar imagem anotada (Ctrl+S)"));
    let st_s = state.clone();
    let out_s = out.clone();
    let app_s = app.clone();
    let err_s = error_cell.clone();
    let cfg_s = config.clone();
    save_btn.connect_clicked(move |_| {
        persist_config(&cfg_s, &st_s.borrow());
        let img = match editor_render_cropped(&st_s.borrow()) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("printshot: editor save failed: {e}");
                *err_s.lock().unwrap() = Some(e);
                app_s.quit();
                return;
            }
        };
        let opts = SaveOpts::new(out_s.clone(), raw, &cfg_s);
        let app2 = app_s.clone();
        let err2 = err_s.clone();
        gtk4::glib::spawn_future_local(async move {
            match editor_save_async(&img, &opts).await {
                Ok(path) => {
                    eprintln!("printshot: editor saved {}", path.display());
                    app2.quit();
                }
                Err(e) => {
                    eprintln!("printshot: editor save failed: {e}");
                    *err2.lock().unwrap() = Some(e);
                    app2.quit();
                }
            }
        });
    });
    toolbar.append(&save_btn);

    // --- Editor keyboard shortcuts: Ctrl+S save, Ctrl+Z/Y undo/redo ---
    let ekeys = gtk4::EventControllerKey::new();
    let st_k = state.clone();
    let area_k = area.clone();
    let out_k = out.clone();
    let app_k = app.clone();
    let err_k = error_cell.clone();
    let cfg_k = config.clone();
    ekeys.connect_key_pressed(move |_, key, _code, mods| {
        use gtk4::glib::Propagation;
        if !mods.contains(gtk4::gdk::ModifierType::CONTROL_MASK) {
            return Propagation::Proceed;
        }
        let Some(ch) = key.to_unicode().map(|c| c.to_ascii_lowercase()) else {
            return Propagation::Proceed;
        };
        match ch {
            's' => {
                persist_config(&cfg_k, &st_k.borrow());
                match editor_render_cropped(&st_k.borrow()) {
                    Ok(img) => {
                        let opts = SaveOpts::new(out_k.clone(), raw, &cfg_k);
                        let app2 = app_k.clone();
                        let err2 = err_k.clone();
                        gtk4::glib::spawn_future_local(async move {
                            match editor_save_async(&img, &opts).await {
                                Ok(path) => {
                                    eprintln!("printshot: editor saved {}", path.display());
                                    app2.quit();
                                }
                                Err(e) => {
                                    eprintln!("printshot: editor save failed: {e}");
                                    *err2.lock().unwrap() = Some(e);
                                    app2.quit();
                                }
                            }
                        });
                    }
                    Err(e) => {
                        eprintln!("printshot: editor save failed: {e}");
                        *err_k.lock().unwrap() = Some(e);
                        app_k.quit();
                    }
                }
                Propagation::Stop
            }
            'c' => {
                persist_config(&cfg_k, &st_k.borrow());
                if let Err(e) = editor_copy_and_reside(&st_k.borrow(), &app_k) {
                    eprintln!("printshot: editor copy failed: {e}");
                    *err_k.lock().unwrap() = Some(e);
                    app_k.quit();
                }
                Propagation::Stop
            }
            'z' => {
                let redo = mods.contains(gtk4::gdk::ModifierType::SHIFT_MASK);
                let mut st = st_k.borrow_mut();
                if redo {
                    st.history.redo();
                } else {
                    st.history.undo();
                }
                area_k.queue_draw();
                Propagation::Stop
            }
            'y' => {
                st_k.borrow_mut().history.redo();
                area_k.queue_draw();
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    });
    window.add_controller(ekeys);

    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&area));
    overlay.add_overlay(&toolbar);
    window.set_child(Some(&overlay));
    eprintln!("printshot: editor opened");
}

/// One fullscreen selection window per output, each showing that output's
/// crop of the stitched frame. Drag creates/moves/resizes the selection
/// (8 handles), arrow keys nudge it (Shift = 10px); releasing a valid
/// drag (or pressing Enter) opens the annotation editor in-place,
/// Esc cancels the whole app.
#[cfg(feature = "gui")]
#[allow(clippy::too_many_arguments)]
fn show_selection_windows(
    app: &gtk4::Application,
    frame: std::rc::Rc<Frame>,
    outputs: &[printshot_core::OutputInfo],
    anchor: &gtk4::ApplicationWindow,
    out: Option<PathBuf>,
    raw: bool,
    error_cell: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    config: &PrintShotConfig,
) {
    use gtk4::prelude::*;

    for (i, info) in outputs.iter().enumerate() {
        let crop = match frame.image.crop(
            info.image_x,
            info.image_y,
            info.image_width,
            info.image_height,
        ) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("printshot: gui skip output {i}: crop failed: {e}");
                continue;
            }
        };
        let surface = match printshot_core::editor::rgba_to_cairo_surface(&crop) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("printshot: gui skip output {i}: surface failed: {e}");
                continue;
            }
        };
        let state = std::rc::Rc::new(std::cell::RefCell::new(SelState {
            surface,
            output_image: std::rc::Rc::new(crop),
            info: *info,
            selection: None,
            drag: None,
            editing: false,
        }));

        let area = gtk4::DrawingArea::new();
        let st_draw = state.clone();
        area.set_draw_func(move |_area, ctx, w, h| {
            draw_selection(ctx, &st_draw.borrow(), w as f64, h as f64);
        });

        // --- Mouse/touch drag: create, move, resize ---
        let drag = gtk4::GestureDrag::new();
        let st_b = state.clone();
        let area_b = area.clone();
        drag.connect_drag_begin(move |_g, x, y| {
            let mut st = st_b.borrow_mut();
            let alloc = area_b.allocation();
            let (lx, ly) = to_logical(&st, alloc, x, y);
            let mode = match st.selection {
                Some(sel) => match hit_handle(sel, lx, ly, 12.0) {
                    Some(handle) => Drag::Resize {
                        handle,
                        start: (lx, ly),
                        orig: sel,
                    },
                    None if inside(sel, lx, ly) => Drag::Move {
                        start: (lx, ly),
                        orig: sel,
                    },
                    None => Drag::New(lx, ly),
                },
                None => Drag::New(lx, ly),
            };
            if let Drag::New(_, _) = mode {
                st.selection = Some((lx, ly, 0.0, 0.0));
            }
            st.drag = Some(mode);
        });
        let st_u = state.clone();
        let area_u = area.clone();
        drag.connect_drag_update(move |_g, dx, dy| {
            let mut st = st_u.borrow_mut();
            let alloc = area_u.allocation();
            let scale_x = st.info.logical_width as f64 / alloc.width().max(1) as f64;
            let scale_y = st.info.logical_height as f64 / alloc.height().max(1) as f64;
            let (ddx, ddy) = (dx * scale_x, dy * scale_y);
            let lw = st.info.logical_width as f64;
            let lh = st.info.logical_height as f64;
            match st.drag {
                Some(Drag::New(x0, y0)) => {
                    st.selection = Some(rect_from_points(x0, y0, x0 + ddx, y0 + ddy, lw, lh));
                }
                Some(Drag::Move { orig, .. }) => {
                    let nx = (orig.0 + ddx).clamp(0.0, (lw - orig.2).max(0.0));
                    let ny = (orig.1 + ddy).clamp(0.0, (lh - orig.3).max(0.0));
                    st.selection = Some((nx, ny, orig.2, orig.3));
                }
                Some(Drag::Resize { handle, orig, .. }) => {
                    st.selection = Some(resize_rect(orig, handle, ddx, ddy, lw, lh));
                }
                None => {}
            }
            area_u.queue_draw();
        });
        let st_e = state.clone();
        let area_e = area.clone();
        let app_e = app.clone();
        let out_e = out.clone();
        let err_e = error_cell.clone();
        let info_e = *info;
        let output_e = state.borrow().output_image.clone();
        let cfg_e = config.clone();
        drag.connect_drag_end(move |_g, _, _| {
            let mut st = st_e.borrow_mut();
            st.drag = None;
            if let Some((_, _, w, h)) = st.selection {
                if w < 2.0 || h < 2.0 {
                    st.selection = None;
                }
            }
            // Auto-open the editor as soon as a valid selection is
            // released (Enter remains as an alternative opener). The
            // selection stays editable inside the editor.
            let valid_sel = st.selection.filter(|s| s.2 >= 2.0 && s.3 >= 2.0);
            if let Some(sel) = valid_sel {
                st.editing = true;
                drop(st);
                match area_e
                    .root()
                    .and_then(|w| w.downcast::<gtk4::ApplicationWindow>().ok())
                {
                    Some(win) => {
                        show_editor(
                            &app_e,
                            &win,
                            &output_e,
                            &info_e,
                            sel,
                            out_e.clone(),
                            raw,
                            err_e.clone(),
                            cfg_e.clone(),
                        );
                        return;
                    }
                    None => {
                        eprintln!("printshot: gui: no root window for editor");
                    }
                }
            }
            area_e.queue_draw();
        });
        area.add_controller(drag);

        // --- Window + keyboard ---
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .decorated(false)
            .build();
        window.set_child(Some(&area));

        let app_quit = app.clone();
        let keys = gtk4::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk4::gdk::Key::Escape {
                app_quit.quit();
                gtk4::glib::Propagation::Stop
            } else {
                gtk4::glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        let keys2 = gtk4::EventControllerKey::new();
        let st_k = state.clone();
        let area_k = area.clone();
        let output_k = state.borrow().output_image.clone();
        let cfg_k = config.clone();
        let info_k = *info;
        let out_k = out.clone();
        let app_k = app.clone();
        let err_k = error_cell.clone();
        keys2.connect_key_pressed(move |_, key, _code, mods| {
            use gtk4::glib::Propagation;
            if st_k.borrow().editing {
                return Propagation::Proceed;
            }
            let shift = mods.contains(gtk4::gdk::ModifierType::SHIFT_MASK);
            let step = if shift { 10.0 } else { 1.0 };
            match key {
                gtk4::gdk::Key::Return | gtk4::gdk::Key::KP_Enter => {
                    let sel = st_k.borrow().selection;
                    if let Some(sel) = sel {
                        match area_k
                            .root()
                            .and_then(|w| w.downcast::<gtk4::ApplicationWindow>().ok())
                        {
                            Some(win) => {
                                st_k.borrow_mut().editing = true;
                                show_editor(
                                    &app_k,
                                    &win,
                                    &output_k,
                                    &info_k,
                                    sel,
                                    out_k.clone(),
                                    raw,
                                    err_k.clone(),
                                    cfg_k.clone(),
                                );
                            }
                            None => {
                                eprintln!("printshot: gui: no root window for editor");
                            }
                        }
                        Propagation::Stop
                    } else {
                        Propagation::Proceed
                    }
                }
                gtk4::gdk::Key::Left
                | gtk4::gdk::Key::Right
                | gtk4::gdk::Key::Up
                | gtk4::gdk::Key::Down => {
                    let (dx, dy) = match key {
                        gtk4::gdk::Key::Left => (-step, 0.0),
                        gtk4::gdk::Key::Right => (step, 0.0),
                        gtk4::gdk::Key::Up => (0.0, -step),
                        _ => (0.0, step),
                    };
                    let mut st = st_k.borrow_mut();
                    if let Some(sel) = st.selection {
                        let lw = st.info.logical_width as f64;
                        let lh = st.info.logical_height as f64;
                        let nx = (sel.0 + dx).clamp(0.0, (lw - sel.2).max(0.0));
                        let ny = (sel.1 + dy).clamp(0.0, (lh - sel.3).max(0.0));
                        st.selection = Some((nx, ny, sel.2, sel.3));
                        area_k.queue_draw();
                        Propagation::Stop
                    } else {
                        Propagation::Proceed
                    }
                }
                _ => Propagation::Proceed,
            }
        });
        window.add_controller(keys2);

        match gdk_monitor_at(anchor, i) {
            Some(monitor) => window.fullscreen_on_monitor(&monitor),
            None => window.fullscreen(),
        }
        eprintln!(
            "printshot: gui selection window {i} logical={}x{} image={}x{}@{},{}",
            info.logical_width,
            info.logical_height,
            info.image_width,
            info.image_height,
            info.image_x,
            info.image_y
        );
        window.present();
    }
}

#[cfg(feature = "gui")]
fn inside(sel: (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= sel.0 && x <= sel.0 + sel.2 && y >= sel.1 && y <= sel.1 + sel.3
}

#[cfg(feature = "gui")]
fn to_logical(st: &SelState, alloc: gtk4::gdk::Rectangle, x: f64, y: f64) -> (f64, f64) {
    let aw = alloc.width().max(1) as f64;
    let ah = alloc.height().max(1) as f64;
    (
        x * st.info.logical_width as f64 / aw,
        y * st.info.logical_height as f64 / ah,
    )
}

#[cfg(feature = "gui")]
fn resize_rect(
    orig: (f64, f64, f64, f64),
    handle: Handle,
    dx: f64,
    dy: f64,
    lw: f64,
    lh: f64,
) -> (f64, f64, f64, f64) {
    let (ox, oy, ow, oh) = orig;
    let mut x = ox;
    let mut y = oy;
    let mut r = ox + ow;
    let mut b = oy + oh;
    match handle {
        Handle::NW | Handle::W | Handle::SW => x += dx,
        _ => {}
    }
    match handle {
        Handle::NE | Handle::E | Handle::SE => r += dx,
        _ => {}
    }
    match handle {
        Handle::NW | Handle::N | Handle::NE => y += dy,
        _ => {}
    }
    match handle {
        Handle::SW | Handle::S | Handle::SE => b += dy,
        _ => {}
    }
    x = x.clamp(0.0, lw);
    y = y.clamp(0.0, lh);
    r = r.clamp(0.0, lw);
    b = b.clamp(0.0, lh);
    if r - x < 2.0 {
        r = (x + 2.0).min(lw);
    }
    if b - y < 2.0 {
        b = (y + 2.0).min(lh);
    }
    (x, y, (r - x).max(0.0), (b - y).max(0.0))
}

#[cfg(feature = "gui")]
fn gdk_monitor_at(window: &gtk4::ApplicationWindow, idx: usize) -> Option<gtk4::gdk::Monitor> {
    use gtk4::prelude::*;
    let display = gtk4::prelude::WidgetExt::display(window);
    let monitors = display.monitors();
    let obj = monitors.item(idx as u32)?;
    obj.downcast::<gtk4::gdk::Monitor>().ok()
}

/// Frozen-frame overlay spike, window-first flow: present a focused
/// fullscreen window, export its portal parent identifier, THEN capture
/// through the portal and show the frozen frame in the window.
/// Esc/click quits. The window-first order is required on GNOME:
/// sandboxed window-less portal requests are denied because only the
/// focused app may show the screenshot access dialog (Phase 0 finding).
/// Selection handles and multi-monitor windows are Phase 1.
#[cfg(feature = "gui")]
fn run_overlay_capture(args: FullArgs, config: &PrintShotConfig) -> Result<(), String> {
    use gtk4::prelude::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let request = match &args.crop {
        Some(c) => parse_crop(c)?,
        None => CaptureRequest::Full,
    };
    let kind: BackendKind = args.backend.into();
    let delay = Duration::from_millis(args.delay_ms);
    let out = args.out.clone();
    let raw = args.raw;
    let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let error_cell = error.clone();

    let app = gtk4::Application::builder()
        .application_id("io.github.printshot.PrintShot")
        .build();

    let config_cap = config.clone();
    app.connect_activate(move |app| {
        let picture = gtk4::Picture::new();
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .decorated(false)
            .build();
        window.fullscreen();
        // Fully transparent until the frozen frame arrives: the window
        // must be mapped+focused for the portal dialog association, but
        // alpha-0 pixels composite invisibly, so the screenshot taken
        // while it is up shows the desktop, not this window.
        let css = gtk4::CssProvider::new();
        css.load_from_data("window { background: transparent; }");
        gtk4::style_context_add_provider_for_display(
            &gtk4::prelude::WidgetExt::display(&window),
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        window.set_child(Some(&picture));

        let app_quit = app.clone();
        let keys = gtk4::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk4::gdk::Key::Escape {
                app_quit.quit();
                gtk4::glib::Propagation::Stop
            } else {
                gtk4::glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        let app_quit = app.clone();
        let click = gtk4::GestureClick::new();
        click.connect_pressed(move |_, _, _, _| app_quit.quit());
        picture.add_controller(click);

        window.present();

        let window2 = window.clone();
        let picture2 = picture.clone();
        let app2 = app.clone();
        let error_cell = error_cell.clone();
        let out2 = out.clone();
        let config2 = config_cap.clone();
        gtk4::glib::spawn_future_local(async move {
            if !delay.is_zero() {
                gtk4::glib::timeout_future(delay).await;
            }
            // Wait until the surface exists so the exported handle is real.
            let mut parent = None;
            for _ in 0..20 {
                if let Some(id) = printshot_capture::WindowIdentifier::from_native(&window2).await {
                    parent = Some(id.to_string());
                    break;
                }
                gtk4::glib::timeout_future(Duration::from_millis(50)).await;
            }
            match printshot_capture::capture_with_chain_parent(request, kind, parent).await {
                Ok(mut outcome) => {
                    if outcome.frame.outputs.is_empty() {
                        let monitors = gdk_monitors(&window2);
                        outcome.frame.outputs = printshot_core::enrich_outputs(
                            outcome.frame.image.width,
                            outcome.frame.image.height,
                            &monitors,
                        );
                    }
                    eprintln!(
                        "printshot: gui backend={} {}x{} in {}ms outputs={}",
                        outcome.backend,
                        outcome.frame.image.width,
                        outcome.frame.image.height,
                        outcome.elapsed_ms,
                        outcome.frame.outputs.len()
                    );
                    for o in &outcome.frame.outputs {
                        eprintln!(
                            "printshot: gui output logical=({},{}) {}x{} scale={} image={}x{}",
                            o.logical_x,
                            o.logical_y,
                            o.logical_width,
                            o.logical_height,
                            o.scale,
                            o.image_width,
                            o.image_height
                        );
                    }
                    if outcome.frame.outputs.is_empty() {
                        // No monitor geometry (enrichment found none):
                        // preserve the Phase 0 spike behavior.
                        if out2.is_some() || !raw {
                            if let Err(e) = save_or_stdout(
                                &outcome.frame,
                                &SaveOpts::new(out2.clone(), false, &config2),
                            ) {
                                eprintln!("printshot: gui save failed: {e}");
                                *error_cell.lock().unwrap() = Some(e);
                                app2.quit();
                                return;
                            }
                        }
                        let texture = gtk4::gdk::MemoryTexture::new(
                            outcome.frame.image.width as i32,
                            outcome.frame.image.height as i32,
                            gtk4::gdk::MemoryFormat::R8g8b8a8,
                            &gtk4::glib::Bytes::from(&outcome.frame.image.data[..]),
                            outcome.frame.image.width as usize * 4,
                        );
                        picture2.set_paintable(Some(&texture));
                    } else {
                        let outputs = outcome.frame.outputs.clone();
                        let frame_rc = std::rc::Rc::new(outcome.frame);
                        window2.close();
                        show_selection_windows(
                            &app2,
                            frame_rc,
                            &outputs,
                            &window2,
                            out2.clone(),
                            raw,
                            error_cell.clone(),
                            &config2,
                        );
                    }
                }
                Err(e) => {
                    eprintln!("printshot: gui capture failed: {e}");
                    *error_cell.lock().unwrap() = Some(e.to_string());
                    app2.quit();
                }
            }
        });
    });

    // Only argv[0]: GTK/GApplication would reject our own CLI options
    // (e.g. --backend) as unknown GTK options.
    let status = app.run_with_args(&["printshot"]);
    if status != gtk4::glib::ExitCode::SUCCESS {
        return Err("gtk application exited with error".into());
    }
    if let Some(e) = error.lock().unwrap().take() {
        return Err(e);
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let config = PrintShotConfig::load();
    let result = match cli.command {
        Command::Full(args) => cmd_full(args, &config),
        Command::Probe(args) => cmd_probe(args),
        Command::Gui(args) => cmd_gui(args, &config),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("printshot: error: {e}");
            ExitCode::FAILURE
        }
    }
}
