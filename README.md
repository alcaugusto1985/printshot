# PrintShot

[![CI](https://github.com/alcaugusto1985/printshot/actions/workflows/ci.yml/badge.svg)](https://github.com/alcaugusto1985/printshot/actions/workflows/ci.yml)
[![Flatpak build](https://github.com/alcaugusto1985/printshot/actions/workflows/flatpak.yml/badge.svg)](https://github.com/alcaugusto1985/printshot/actions/workflows/flatpak.yml)

Screenshot and annotation tool for Linux (X11 + Wayland), inspired by the
annotation speed of Flameshot and the capture flow of KDE Spectacle.
Rust + GTK4, Flatpak-first distribution, GPL-3.0-or-later.

> **Status: Phase 0 (capture spikes).** X11 and xdg-desktop-portal backends
> work; the annotation editor is Phase 1. See `docs/phase0-results.md`.

## Build

```sh
# Native development setup (Debian/Ubuntu):
scripts/dev-setup.sh

# Capture spikes without GTK dev files (CLI only):
cargo build
./target/debug/printshot probe                    # auto-detect session
./target/debug/printshot full --out ~/print.png   # save PNG
./target/debug/printshot full --raw > print.png   # PNG to stdout

# GUI overlay spike (needs libgtk-4-dev + pkg-config):
cargo build --features gui
./target/debug/printshot gui                      # Esc/click exits
```

## Layout

- `crates/printshot-core` — frame types, logical→pixel mapping, PNG export
- `crates/printshot-capture` — backends: X11 (`x11rb`), portal, (wlroots later)
- `crates/printshot` — CLI + GTK overlay/editor (Phase 1)
- `packaging/flatpak` — Flatpak manifest (draft, Phase 0)
- `docs/` — architecture decisions and the compatibility test matrix

License: GPL-3.0-or-later (see `LICENSE`).
