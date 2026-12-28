// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal user configuration persisted as a small TOML-subset file at
//! `$XDG_CONFIG_HOME/printshot/config.toml` (fallback `~/.config/...`).
//!
//! Only the keys this app writes are understood (`save_dir`, `format`,
//! `last_color`, `last_tool`); unknown keys and comments are ignored so
//! hand edits never break loading. Missing/corrupt file => defaults.

use std::path::PathBuf;

use crate::{CoreError, ExportFormat};

#[derive(Debug, Clone, PartialEq)]
pub struct PrintShotConfig {
    /// Default directory for saved captures (None = XDG Pictures/Screenshots).
    pub save_dir: Option<PathBuf>,
    pub format: ExportFormat,
    /// Last editor color, "#rrggbb".
    pub last_color: Option<String>,
    /// Last editor tool name ("arrow", "rect", ...).
    pub last_tool: Option<String>,
}

impl Default for PrintShotConfig {
    fn default() -> Self {
        Self {
            save_dir: None,
            format: ExportFormat::Png,
            last_color: None,
            last_tool: None,
        }
    }
}

impl PrintShotConfig {
    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from(".config"));
        base.join("printshot").join("config.toml")
    }

    pub fn load() -> Self {
        match std::fs::read_to_string(Self::config_path()) {
            Ok(text) => Self::parse(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), CoreError> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| CoreError::Image(format!("create {}: {e}", parent.display())))?;
        }
        std::fs::write(&path, self.serialize())
            .map_err(|e| CoreError::Image(format!("write {}: {e}", path.display())))
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("# PrintShot configuration\n");
        if let Some(dir) = &self.save_dir {
            out.push_str(&format!("save_dir = \"{}\"\n", dir.display()));
        }
        out.push_str(&format!("format = \"{}\"\n", self.format.extension()));
        if let Some(c) = &self.last_color {
            out.push_str(&format!("last_color = \"{c}\"\n"));
        }
        if let Some(t) = &self.last_tool {
            out.push_str(&format!("last_tool = \"{t}\"\n"));
        }
        out
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches('"');
            match key.trim() {
                "save_dir" => cfg.save_dir = Some(PathBuf::from(value)),
                "format" => {
                    if let Ok(f) = value.parse::<ExportFormat>() {
                        cfg.format = f;
                    }
                }
                "last_color" => cfg.last_color = Some(value.to_string()),
                "last_tool" => cfg.last_tool = Some(value.to_string()),
                _ => {}
            }
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_roundtrip_all_keys() {
        let text = "# comment\nsave_dir = \"/home/u/Pictures\"\nformat = \"webp\"\n\
                    last_color = \"#00ff00\"\nlast_tool = \"rect\"\nunknown = \"x\"\n";
        let cfg = PrintShotConfig::parse(text);
        assert_eq!(cfg.save_dir, Some(PathBuf::from("/home/u/Pictures")));
        assert_eq!(cfg.format, ExportFormat::WebP);
        assert_eq!(cfg.last_color.as_deref(), Some("#00ff00"));
        assert_eq!(cfg.last_tool.as_deref(), Some("rect"));
        let reparsed = PrintShotConfig::parse(&cfg.serialize());
        assert_eq!(cfg, reparsed);
    }

    #[test]
    fn parse_defaults_on_garbage() {
        assert_eq!(PrintShotConfig::parse(""), PrintShotConfig::default());
        assert_eq!(
            PrintShotConfig::parse("format = \"bmp\"\n===\n"),
            PrintShotConfig::default()
        );
    }
}
