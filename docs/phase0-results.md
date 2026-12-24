# Phase 0 results — capture spikes

Date: 2026-12-23 · Status: **code complete; tested on 1 of 3 planned
environments** (see "Still pending" — the go/no-go gate is only fully
met after the pending matrix runs).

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
| X11 backend (`x11rb` GetImage on root) | ⚠️ Mechanism compiles and connects, but under Wayland `$DISPLAY` is XWayland rootless: `GetImage` fails with X11 `Match` error. **Valid only in a real X11 session** — still needs a true-X11 run. |
| Multi-monitor portal format | 📌 **Decision:** GNOME portal returns **one stitched image** of the whole virtual desktop (3286 = 1920+1366 logical width @ scale 1), **no output geometry**. ⇒ `Frame { image: single stitched, outputs: [] }`; the app layer enriches `outputs` from GDK monitors before any logical cropping (Phase 1). |
| GTK overlay (frozen frame, fullscreen toplevel) | ✅ Compiles with `--features gui`; ran fullscreen on the live GNOME session and stayed responsive. Selection handles / per-monitor windows are Phase 1. |
| Clipboard lifetime (Wayland) | 📌 `wl-copy --foreground` test: clipboard **survived the owner's death on GNOME** (Mutter caches selections). This is compositor-dependent (wlroots compositors without a manager lose it). ⇒ Keep the Phase 1 design: resident single instance owns the clipboard; verify per-DE in the matrix. |
| Release binary (CLI-only build) | 3.8 MB stripped; `--help` in ~2 ms. Portal capture latency dominated by compositor + decode, not startup. |

## Design decisions locked by Phase 0

1. **Freeze-then-select confirmed** for the portal path: one stitched
   still + app-side selection over it. No compositor region protocol
   assumed; `AvailableTargets` exists but is unused in Phase 0.
2. **Auto chain on Wayland = portal only.** X11 is excluded because
   XWayland can fail (`Match`) or potentially return a bogus rootless
   image. Explicit `--backend x11` remains available for smoke tests.
3. **Async caveat:** `capture_blocking` drives the portal on a throwaway
   Tokio runtime (CLI spikes). Phase 1 must integrate `zbus`/`ashpd`
   with the GLib main context instead of blocking the UI thread.
4. **Outputs enrichment is an app-layer (GDK) responsibility**, not the
   capture layer's — the portal simply does not provide geometry.

## Still pending (go/no-go gate for Phase 1)

- [ ] Real **X11 session** run (Ubuntu X11 / XFCE): `probe --backend x11`
      must produce a valid PNG (expected to pass; only XWayland was tested).
- [ ] **Fedora GNOME Wayland** and **KDE Plasma Wayland** runs of
      `probe --backend portal` (KDE portal behavior may differ; KWin
      D-Bus accelerator is Phase 2).
- [ ] **Flatpak build** validation: `flatpak-builder` manifest (draft in
      `packaging/flatpak/`), portal `talk-name`s, X11 socket in an X11
      session, clipboard ownership inside the sandbox.
- [ ] Fractional scaling (125/150%) capture + GDK output enrichment.

## Commands used

```sh
cargo test
cargo build --release
./target/release/printshot probe --backend portal --out /tmp/opencode/phase0-portal.png
./target/release/printshot probe --backend x11    --out /tmp/opencode/phase0-x11.png
./target/release/printshot full --raw > /tmp/opencode/phase0-raw.png
cargo build --features gui   # needs libgtk-4-dev + pkg-config
./target/debug/printshot gui --backend portal
```
