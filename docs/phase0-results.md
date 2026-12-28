# Phase 0 results — capture spikes

Date: 2026-12-23 (Flatpak validation added 2026-12-24) · Status:
**code complete; tested on 1 of 3 planned environments** (see "Still
pending" — the go/no-go gate is only fully met after the pending
matrix runs). Flatpak build + in-sandbox portal capture now validated.

## Environment tested

- Ubuntu 26.10, GNOME on **Wayland**, 2 monitors (1920×1080 @ scale 1.0 +
  1366×768 @ scale 1.0, side by side), GTK 4.24, Rust 1.100.
- `grim` confirmed unusable here (Mutter lacks `wlr-screencopy`):
  "compositor doesn't support the screen capture protocol" — expected,
  recorded so nobody wastes time on it for GNOME.

## Results

| Spike | Result |
|---|---|
| Portal Screenshot (`ashpd` 0.14, `interactive=false`) | ✅ PNG 3286×1080 in ~750 ms (release, 3 runs: 708–819 ms). Content verified (625 distinct colors in a 64×64 downscale). |
| `full` (auto) + `full --raw` | ✅ Auto resolves to portal on Wayland; raw PNG to stdout decodes at identical size. |
| X11 backend (`x11rb` GetImage on root) | ⚠️ Under Wayland `$DISPLAY` is XWayland rootless: `GetImage` fails with X11 `Match` error (expected). ✅ **Real X11 session verified 2026-12-24** (XFCE on Xorg): `probe --backend x11` produced a valid PNG (`~/print-x11.png`, 1366×768 RGBA, content verified). Caveat: that XFCE session exposed a single 1366×768 output — multi-monitor X11 root geometry still to verify. |
| Multi-monitor portal format | 📌 **Decision:** GNOME portal returns **one stitched image** of the whole virtual desktop (3286 = 1920+1366 logical width @ scale 1), **no output geometry**. ⇒ `Frame { image: single stitched, outputs: [] }`; the app layer enriches `outputs` from GDK monitors before any logical cropping (Phase 1). |
| GTK overlay (frozen frame, fullscreen toplevel) | ✅ Compiles with `--features gui`; ran fullscreen on the live GNOME session and stayed responsive. Selection handles / per-monitor windows are Phase 1. |
| Clipboard lifetime (Wayland) | 📌 `wl-copy --foreground` test: clipboard **survived the owner's death on GNOME** (Mutter caches selections). This is compositor-dependent (wlroots compositors without a manager lose it). ⇒ Keep the Phase 1 design: resident single instance owns the clipboard; verify per-DE in the matrix. |
| Release binary (CLI-only build) | 3.8 MB stripped; `--help` in ~2 ms. Portal capture latency dominated by compositor + decode, not startup. |
| Flatpak build (GNOME 51 runtime/SDK) | ✅ Built+installed (`--user`). Two draft-manifest bugs found by the real build: `buildsystem`/`build-commands`/`sources` belong to a **module**, not the manifest; and the GNOME 51 SDK ships no cargo and has no published rust SDK extension (builder always resolves extensions against SDK version 51) ⇒ toolchain is the official `rust-1.100.1` dist tarball **source** in the manifest, installed in-build. Crates are vendored locally (`cargo vendor` + `.cargo/config.toml`, gitignored; proper `flatpak-cargo-generator` sources are Phase 1). |
| Portal capture **inside the sandbox** | ✅ Works via the `gui` window-first flow (3286×1080, ~650 ms after the one-time permission). CLI `probe` inside the sandbox is **denied**: GNOME shows the screenshot access dialog only for the *focused* app ("Only the focused app is allowed to show a system access dialog", `xdg-desktop-portal` journal). Native CLI runs are denied the same way when unfocused. ⇒ **Decision:** present a focused (fully transparent, alpha-0) fullscreen window first, export its handle (`WindowIdentifier::from_native`, xdg-foreign), capture with that parent, then show the frozen frame. Verified on host: captured PNG is the real desktop (792 distinct colors), the transparent window does not pollute it. `ashpd` switched to the `async-io` runtime so portal calls run on the GLib main context. |
| Saving to host `~/Pictures/Screenshots` from sandbox | ⚠️ In-sandbox save returned Ok while running, but the PNG did **not** materialize in the host directory afterwards (direct-path writes don't persist as expected through the `xdg-pictures/screenshots` mount here). ⇒ Phase 1: save via the portal **FileChooser (SaveFile)** for Flatpak; direct paths are for native builds. |

## Design decisions locked by Phase 0

1. **Freeze-then-select confirmed** for the portal path: one stitched
   still + app-side selection over it. No compositor region protocol
   assumed; `AvailableTargets` exists but is unused in Phase 0.
2. **Auto chain on Wayland = portal only.** X11 is excluded because
   XWayland can fail (`Match`) or potentially return a bogus rootless
   image. Explicit `--backend x11` remains available for smoke tests.
3. **Async runtime:** `ashpd`/`zbus` uses the `async-io` runtime (not
   Tokio), so portal calls run on the GLib main context from the GTK
   app. `capture_blocking` (CLI) still drives the chain on a throwaway
   Tokio runtime; that also reaches the portal (denials above are
   focus/permission denials, not transport errors).
4. **Window-first portal flow (sandbox requirement):** focused,
   transparent toplevel first → parent identifier → capture → show
   frozen frame. Unfocused CLI portal requests are denied by GNOME
   when a permission dialog would be required.
5. **Outputs enrichment is an app-layer (GDK) responsibility**, not the
   capture layer's — the portal simply does not provide geometry.

## Phase 1 progress

- **Sprint A item 3 — GDK output enrichment** ✅ (`enrich_outputs` in
  `printshot-core`, applied in the `gui` flow; verified live at scale
  1.0 on two monitors). `OutputInfo` now also carries the output's
  pixel offset (`image_x`/`image_y`) inside the stitched frame.
- **Sprint A item 4 — selection windows** ✅ implemented: one
  fullscreen window per output showing that output's crop; drag
  creates/moves, 8 handles resize, arrow keys nudge (Shift = 10px),
  Enter crops via `frame_pixel_rect` and saves, Esc cancels. Smoke
  verified (2 windows created, no panics). **Live manual verification
  done 2026-12-28**: selection windows appear individually on each
  monitor (`fullscreen_on_monitor` works on GNOME/Wayland) and areas
  can be selected independently per monitor. Fractional scaling
  verified 2026-12-28 (see pending list below).

- **Sprint B — editor core foundation** ✅: `printshot-core::editor`
  with `Document` (immutable base + vector `Annotation`s: arrow, rect
  w/ optional fill, line, highlight, freehand, text), Cairo rendering
  shared by interactive/export paths, `History` undo/redo, and PNG
  export.
- **Sprint B — editor UI** ✅ implemented: Enter on a confirmed
  selection opens the editor in that monitor's window (toolbar with
  Select/Arrow/Rect/Line/Highlight/Draw/Text tools, preset palette +
  custom color button, thickness scale, Rect fill toggle, Undo/Redo
  buttons, Save; Ctrl+S save, Ctrl+Z/Y undo/redo; text via popover
  entry with size spin). Smoke-verified startup (selection windows
  intact, no panics); **live manual verification approved 2026-12-28**
  (all editor features exercised by the user).
- **Sprint B — editor visual + pt-BR strings** ✅: floating translucent
  rounded toolbar card (grouped separators, checked-tool accent,
  selected-palette ring, accent Save button, tooltips) and all
  user-visible editor/selection strings in pt-BR. Full i18n
  infrastructure (gettext/locale) deferred to the final polish phase.
  Toolbar backdrop is frosted with a real downscale-blur of the
  rendered document behind the card (GTK exposes no compositor
  backdrop blur; the CSS `backdrop-filter` is included as a
  progressive enhancement only).
- **Sprint B — auto-open editor + editable selection** ✅: releasing
  the mouse after a drag auto-opens the editor (Enter still works).
  The editor now works over the full output image with the selection
  as an editable overlay — handles always grabbable, Select tool
  moves the selection or objects, drawing tools annotate in output
  pixels, and Save crops the rendered output to the current
  selection. **Live manual verification approved 2026-12-28**: editor
  auto-opens on mouse release, selection remains editable in the
  editor, and the frosted toolbar backdrop renders as intended.

- **Sprint C — export & config** ✅: Copiar button / Ctrl+C copies the
  annotated crop to the clipboard and keeps the process resident
  (`app.hold()` guard intentionally forgotten; windows close, app
  stays alive holding clipboard ownership, relaunches reactivate it).
  Saving inside Flatpak (no explicit `--out`) goes through the
  **FileChooser portal**; native builds write directly honoring
  config `save_dir` and format (PNG/WebP; explicit output extension
  wins). Minimal config at `$XDG_CONFIG_HOME/printshot/config.toml`
  (save_dir, format, last_color, last_tool — persisted on save/copy).
  Flatpak rebuilt successfully; **live copy/save verification approved
  2026-12-28** (Copiar with resident clipboard and Salvar via portal).

## Planned Phase 2 scope (locked 2026-12-28)

In order, nothing pulled forward into Phase 1:

1. ✅ Live fractional-scaling verification (125%/150%) — done 2026-12-28;
   Sprint A acceptance met.
2. Compatibility matrix: Fedora (GNOME) + KDE Plasma (VM smoke, bare
   metal for final acceptance).
3. System tray + autostart resident mode, including the
   **GlobalShortcuts portal** (`org.freedesktop.portal.GlobalShortcuts`)
   so a system-wide activation shortcut (e.g. Ctrl+Shift+S, enabled by
   the user in DE settings) launches capture — Wayland has no other
   legitimate global-key mechanism for apps.
4. wlroots screencopy backend (Hyprland/Sway/river).
5. Redact tool (blur/pixelate region).
6. AppImage + native packages (.deb/.rpm/Arch) and Flathub submission
   after final name/AppID decision.

## Still pending (go/no-go gate for Phase 1)

- [x] Real **X11 session** run (XFCE/Xorg, 2026-12-24): valid PNG
      1366×768. Multi-monitor X11 root still unverified (single output
      was exposed by that session).
- [ ] **Fedora GNOME Wayland** and **KDE Plasma Wayland** runs of
      `probe --backend portal` (KDE portal behavior may differ; KWin
      D-Bus accelerator is Phase 2).
- [x] **Flatpak build** validation: builds+installs; portal capture
      inside the sandbox works via the window-first `gui` flow.
- [ ] Flatpak follow-up: X11 socket inside an X11 session. (FileChooser
      save and resident clipboard were implemented in Sprint C and
      live-verified 2026-12-28.)
- [x] Fractional scaling live test (2026-12-28, user-run): works at
      125% and 150%. Retained artifact at 125%: crop 1822×911 px =
      1458×729 logical × 1.25 exactly, confirming the logical→pixel
      mapping; at 150% the user reported correct behavior (no artifact
      retained). GDK enrichment was already verified at scale 1.0 on
      two monitors (1920×1080 + 1366×768).

## Commands used

```sh
cargo test
cargo build --release
./target/release/printshot probe --backend portal --out /tmp/opencode/phase0-portal.png
./target/release/printshot probe --backend x11    --out /tmp/opencode/phase0-x11.png
./target/release/printshot full --raw > /tmp/opencode/phase0-raw.png
cargo build --features gui   # needs libgtk-4-dev + pkg-config
./target/debug/printshot gui --backend portal

# Flatpak (local validation; vendor/ + .cargo/config.toml are generated
# locally and gitignored — see manifest header):
cargo vendor vendor        # + .cargo/config.toml source replacement
cargo clean
flatpak-builder --user --install --force-clean build-dir \
  packaging/flatpak/io.github.printshot.PrintShot.yml
flatpak run io.github.printshot.PrintShot gui --backend portal \
  --out ~/Pictures/Screenshots/phase0-flatpak-gui.png
```
