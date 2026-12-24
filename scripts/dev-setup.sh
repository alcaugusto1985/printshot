#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Development environment for Debian/Ubuntu-based distros.
# For other distros install the equivalents: Rust (rustup), GTK4 dev
# files + pkg-config, and flatpak-builder.
set -eu

if command -v apt-get >/dev/null 2>&1; then
    sudo apt-get update
    sudo apt-get install -y \
        build-essential pkg-config \
        libgtk-4-dev libglib2.0-dev libpango1.0-dev libcairo2-dev \
        libgdk-pixbuf-2.0-dev libgraphene-1.0-dev libharfbuzz-dev \
        flatpak flatpak-builder wl-clipboard
else
    echo "apt-get not found: install Rust via rustup and the GTK4 development" >&2
    echo "files + pkg-config + flatpak-builder equivalents for your distro." >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "Installing Rust (user-local, via rustup)..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --profile minimal
    export PATH="$HOME/.cargo/bin:$PATH"
fi

cargo --version
echo "Dev environment ready. Try: cargo run -- probe --backend portal"
