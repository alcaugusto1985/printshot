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
use printshot_core::{CaptureRequest, Frame};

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

fn default_out_path() -> PathBuf {
    let base = std::env::var_os("XDG_PICTURES_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures")))
        .unwrap_or_else(|| PathBuf::from("."));
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    base.join("Screenshots")
        .join(format!("printshot-{secs}.png"))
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

fn save_or_stdout(frame: &Frame, out: &Option<PathBuf>, raw: bool) -> Result<PathBuf, String> {
    if raw {
        let bytes = frame.image.encode_png().map_err(|e| e.to_string())?;
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(&bytes)
            .map_err(|e| format!("write stdout: {e}"))?;
        stdout.flush().map_err(|e| format!("flush stdout: {e}"))?;
        return Ok(PathBuf::from("-"));
    }
    let path = out.clone().unwrap_or_else(default_out_path);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    frame
        .image
        .save_png(&path)
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    Ok(path)
}

fn cmd_full(args: FullArgs) -> Result<(), String> {
    let outcome = capture(&args)?;
    let path = save_or_stdout(&outcome.frame, &args.out, args.raw)?;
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
fn cmd_gui(args: FullArgs) -> Result<(), String> {
    run_overlay_capture(args)
}

#[cfg(not(feature = "gui"))]
fn cmd_gui(_args: FullArgs) -> Result<(), String> {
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

/// Frozen-frame overlay spike, window-first flow: present a focused
/// fullscreen window, export its portal parent identifier, THEN capture
/// through the portal and show the frozen frame in the window.
/// Esc/click quits. The window-first order is required on GNOME:
/// sandboxed window-less portal requests are denied because only the
/// focused app may show the screenshot access dialog (Phase 0 finding).
/// Selection handles and multi-monitor windows are Phase 1.
#[cfg(feature = "gui")]
fn run_overlay_capture(args: FullArgs) -> Result<(), String> {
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
                    if out2.is_some() || !raw {
                        if let Err(e) = save_or_stdout(&outcome.frame, &out2, false) {
                            eprintln!("printshot: gui save failed: {e}");
                            *error_cell.lock().unwrap() = Some(e);
                            app2.quit();
                            return;
                        }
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
                    let texture = gtk4::gdk::MemoryTexture::new(
                        outcome.frame.image.width as i32,
                        outcome.frame.image.height as i32,
                        gtk4::gdk::MemoryFormat::R8g8b8a8,
                        &gtk4::glib::Bytes::from(&outcome.frame.image.data[..]),
                        outcome.frame.image.width as usize * 4,
                    );
                    picture2.set_paintable(Some(&texture));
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
    let result = match cli.command {
        Command::Full(args) => cmd_full(args),
        Command::Probe(args) => cmd_probe(args),
        Command::Gui(args) => cmd_gui(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("printshot: error: {e}");
            ExitCode::FAILURE
        }
    }
}
