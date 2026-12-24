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
    let outcome = capture(&args)?;
    if args.out.is_some() || !args.raw {
        save_or_stdout(&outcome.frame, &args.out, false)?;
    }
    run_overlay(outcome.frame)
}

#[cfg(not(feature = "gui"))]
fn cmd_gui(_args: FullArgs) -> Result<(), String> {
    Err("gui overlay not compiled in. Build with `--features gui` (requires libgtk-4-dev + pkg-config). Phase 0 capture spikes: use `full`/`probe`.".into())
}

/// Minimal frozen-frame overlay spike: fullscreen picture of the captured
/// frame, Esc/click quits. Selection handles and multi-monitor windows are
/// Phase 1 — this only proves a fullscreen toplevel can cover the session
/// and receive input on the compositor it runs on.
#[cfg(feature = "gui")]
fn run_overlay(frame: Frame) -> Result<(), String> {
    use gtk4::prelude::*;

    let app = gtk4::Application::builder()
        .application_id("io.github.printshot.Phase0Spike")
        .build();

    app.connect_activate(move |app| {
        let texture = gtk4::gdk::MemoryTexture::new(
            frame.image.width as i32,
            frame.image.height as i32,
            gtk4::gdk::MemoryFormat::R8g8b8a8,
            &gtk4::glib::Bytes::from(&frame.image.data[..]),
            frame.image.width as usize * 4,
        );
        let picture = gtk4::Picture::for_paintable(&texture);

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .decorated(false)
            .build();
        window.fullscreen();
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
    });

    let status = app.run();
    if status != gtk4::glib::ExitCode::SUCCESS {
        return Err("gtk application exited with error".into());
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
