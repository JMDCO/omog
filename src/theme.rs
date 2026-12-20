use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemePalette {
    pub name: String,
    pub source: String,
    pub mode: String,
    pub bg: String,
    pub bg_surface: String,
    pub bg_elevated: String,
    pub fg: String,
    pub fg_muted: String,
    pub accent: String,
    pub selection: String,
    pub border: String,
    pub ok: String,
    pub warn: String,
    pub err: String,
    pub info: String,
}

impl ThemePalette {
    pub fn dark() -> Self {
        Self {
            name: "omog-dark".into(),
            source: "builtin".into(),
            mode: "dark".into(),
            bg: "#0f1419".into(),
            bg_surface: "#171d24".into(),
            bg_elevated: "#1f2731".into(),
            fg: "#e6edf3".into(),
            fg_muted: "#8b949e".into(),
            accent: "#58a6ff".into(),
            selection: "#263344".into(),
            border: "#30363d".into(),
            ok: "#3fb950".into(),
            warn: "#d29922".into(),
            err: "#f85149".into(),
            info: "#39c5cf".into(),
        }
    }

    pub fn light() -> Self {
        Self {
            name: "omog-light".into(),
            source: "builtin".into(),
            mode: "light".into(),
            bg: "#ffffff".into(),
            bg_surface: "#f3f5f8".into(),
            bg_elevated: "#eaeef3".into(),
            fg: "#1f2933".into(),
            fg_muted: "#5b6672".into(),
            accent: "#2f5c8c".into(),
            selection: "#d4dae1".into(),
            border: "#cbd2d9".into(),
            ok: "#2e7d32".into(),
            warn: "#a67500".into(),
            err: "#b71c1c".into(),
            info: "#00796b".into(),
        }
    }

    pub fn high_contrast() -> Self {
        Self {
            name: "omog-high-contrast".into(),
            source: "builtin".into(),
            mode: "high-contrast".into(),
            bg: "#000000".into(),
            bg_surface: "#0d0d0d".into(),
            bg_elevated: "#1a1a1a".into(),
            fg: "#ffffff".into(),
            fg_muted: "#d4d4d4".into(),
            accent: "#ffd700".into(),
            selection: "#0047ab".into(),
            border: "#ffffff".into(),
            ok: "#00ff7f".into(),
            warn: "#ffae00".into(),
            err: "#ff4d4d".into(),
            info: "#00e5ff".into(),
        }
    }

    pub fn load_for_mode(mode: &str, omarchy_current_dir: &Path) -> Self {
        match mode.to_ascii_lowercase().as_str() {
            "dark" => Self::dark(),
            "light" => Self::light(),
            "high-contrast" | "hc" => Self::high_contrast(),
            _ => Self::load_omarchy(omarchy_current_dir).unwrap_or_else(Self::dark),
        }
    }

    pub fn load_omarchy(omarchy_current_dir: &Path) -> Option<Self> {
        let colors_path = omarchy_current_dir.join("theme/colors.toml");
        let fallback_colors_path = omarchy_current_dir.join("colors.toml");
        let path = if colors_path.exists() {
            colors_path
        } else if fallback_colors_path.exists() {
            fallback_colors_path
        } else {
            return None;
        };

        let raw = std::fs::read_to_string(&path).ok()?;
        let table: HashMap<String, toml::Value> = toml::from_str(&raw).ok()?;
        let get = |k: &str| -> Option<String> {
            table.get(k).and_then(|v| v.as_str()).map(|s| s.trim().to_string())
        };

        let name = std::fs::read_to_string(omarchy_current_dir.join("theme.name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "omarchy-active".to_string());

        let mode = get("mode").unwrap_or_else(|| "dark".to_string());
        let base = if mode.eq_ignore_ascii_case("light") {
            Self::light()
        } else {
            Self::dark()
        };

        let bg = get("background").or_else(|| get("color0")).unwrap_or(base.bg);
        let bg_surface = get("dark_background")
            .or_else(|| get("lighter_background"))
            .unwrap_or(base.bg_surface);
        let bg_elevated = get("darker_background")
            .or_else(|| get("selection"))
            .unwrap_or(base.bg_elevated);
        let fg = get("foreground").or_else(|| get("color7")).unwrap_or(base.fg);
        let fg_muted = get("light_foreground")
            .or_else(|| get("dark_foreground"))
            .or_else(|| get("muted"))
            .or_else(|| get("color8"))
            .unwrap_or(base.fg_muted);
        let accent = get("accent")
            .or_else(|| get("blue"))
            .or_else(|| get("color4"))
            .unwrap_or(base.accent);
        let selection = get("selection").unwrap_or(base.selection);
        let border = get("muted")
            .or_else(|| get("selection"))
            .unwrap_or(base.border);
        let ok = get("green").or_else(|| get("color2")).unwrap_or(base.ok);
        let warn = get("yellow")
            .or_else(|| get("orange"))
            .or_else(|| get("color3"))
            .unwrap_or(base.warn);
        let err = get("red").or_else(|| get("color1")).unwrap_or(base.err);
        let info = get("cyan").or_else(|| get("color6")).unwrap_or(base.info);

        Some(Self {
            name,
            source: "omarchy".into(),
            mode,
            bg,
            bg_surface,
            bg_elevated,
            fg,
            fg_muted,
            accent,
            selection,
            border,
            ok,
            warn,
            err,
            info,
        })
    }

    pub fn to_css(&self) -> String {
        format!(
            ":root {{\n  --omog-bg: {};\n  --omog-surface: {};\n  --omog-elevated: {};\n  --omog-fg: {};\n  --omog-muted: {};\n  --omog-accent: {};\n  --omog-selection: {};\n  --omog-border: {};\n  --omog-ok: {};\n  --omog-warn: {};\n  --omog-err: {};\n  --omog-info: {};\n  color-scheme: {};\n}}\n",
            self.bg,
            self.bg_surface,
            self.bg_elevated,
            self.fg,
            self.fg_muted,
            self.accent,
            self.selection,
            self.border,
            self.ok,
            self.warn,
            self.err,
            self.info,
            if self.mode == "light" { "light" } else { "dark" }
        )
    }

    pub fn hex_to_ratatui(hex: &str) -> Color {
        let s = hex.trim().trim_start_matches('#');
        if s.len() == 6
            && let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&s[0..2], 16),
                u8::from_str_radix(&s[2..4], 16),
                u8::from_str_radix(&s[4..6], 16),
            )
        {
            return Color::Rgb(r, g, b);
        }
        Color::Reset
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_omarchy_colors_toml() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("theme")).unwrap();
        std::fs::write(dir.path().join("theme.name"), "slate-light\n").unwrap();
        std::fs::write(
            dir.path().join("theme/colors.toml"),
            "mode = \"light\"\naccent = \"#3b6ea5\"\nbackground = \"#ffffff\"\ndark_background = \"#f3f5f8\"\nforeground = \"#1f2933\"\nred = \"#c0504d\"\ngreen = \"#5b9357\"\n",
        )
        .unwrap();

        let p = ThemePalette::load_omarchy(dir.path()).expect("should load");
        assert_eq!(p.name, "slate-light");
        assert_eq!(p.source, "omarchy");
        assert_eq!(p.mode, "light");
        assert_eq!(p.accent, "#3b6ea5");
        assert!(p.to_css().contains("--omog-accent: #3b6ea5;"));
    }

    #[test]
    fn falls_back_cleanly_when_missing() {
        let dir = tempdir().unwrap();
        let p = ThemePalette::load_for_mode("omarchy", dir.path());
        assert_eq!(p.source, "builtin");
        assert_eq!(p.mode, "dark");
    }
}
